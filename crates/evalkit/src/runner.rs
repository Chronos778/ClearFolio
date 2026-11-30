use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use engine::classifier::{RouteDisposition, classify_document};
use engine::extractors::CompositeExtractor;
use engine::memory;
use engine::naming::{NamingConfig, build_target_filename};
use engine::ocr::WindowsOcrEngine;
use engine::traits::OcrEngine;
use serde::{Deserialize, Serialize};

use crate::EvalMetrics;
use crate::generator::EvalSample;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibrationBin {
    pub bin_range: String,
    pub count: usize,
    pub avg_confidence: f64,
    pub empirical_accuracy: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormatLatency {
    pub format_kind: String,
    pub count: usize,
    pub p50_ms: f64,
    pub p95_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalRunOutput {
    pub metrics: EvalMetrics,
    pub degraded_count: usize,
    pub available_ocr_languages: Vec<String>,
    pub missing_target_ocr_languages: Vec<String>,
    pub calibration_bins: Vec<CalibrationBin>,
    pub latency_by_format: Vec<FormatLatency>,
    pub error_examples: Vec<String>,
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn normalize_vendor(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Runs the full M1 extraction + rules + naming evaluation across `corpus_dir/manifest.jsonl`.
pub fn run_m1_eval(corpus_dir: &Path) -> Result<EvalRunOutput, String> {
    let manifest_path = corpus_dir.join("manifest.jsonl");
    let file = File::open(&manifest_path)
        .map_err(|e| format!("failed opening {}: {e}", manifest_path.display()))?;
    let mut samples = Vec::new();
    for line in BufReader::new(file).lines() {
        let line = line.map_err(|e| e.to_string())?;
        if !line.trim().is_empty() {
            let s: EvalSample = serde_json::from_str(&line).map_err(|e| e.to_string())?;
            samples.push(s);
        }
    }

    let ocr = Arc::new(WindowsOcrEngine::new());
    let available_ocr_languages = ocr
        .available_languages()
        .map(|ls| ls.into_iter().map(|l| l.tag).collect())
        .unwrap_or_default();
    let missing_target_ocr_languages = ocr
        .missing_languages(&["en-US", "hi-IN", "mr-IN", "es-ES", "de-DE", "ja-JP"])
        .unwrap_or_default();

    let extractor = CompositeExtractor::with_ocr(ocr);
    let naming_cfg = NamingConfig::default();

    let mut type_correct = 0usize;
    let mut vendor_total = 0usize;
    let mut vendor_exact = 0usize;
    let mut amount_total = 0usize;
    let mut amount_exact = 0usize;
    let mut date_total = 0usize;
    let mut date_exact = 0usize;

    let mut auto_total = 0usize;
    let mut auto_correct = 0usize;
    let mut not_sure_count = 0usize;
    let mut degraded_count = 0usize;

    let mut all_latencies_ms = Vec::with_capacity(samples.len());
    let mut by_format: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut bins: Vec<(usize, f64, usize)> = vec![(0, 0.0, 0); 10];
    let mut peak_ram_mb = 0.0f64;
    let mut error_examples = Vec::new();

    for (idx, sample) in samples.iter().enumerate() {
        if sample.degraded {
            degraded_count += 1;
        }
        let path = corpus_dir.join(&sample.rel_path);
        let t0 = Instant::now();
        let extracted = match extractor.extract_file(&path) {
            Ok(c) => c,
            Err(e) => {
                if error_examples.len() < 10 {
                    error_examples.push(format!("{}: extract error: {e}", sample.rel_path));
                }
                continue;
            }
        };

        let decision = classify_document(&path, &extracted);
        let _proposed = build_target_filename(&path, &decision, &naming_cfg);
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

        all_latencies_ms.push(elapsed_ms);
        by_format
            .entry(sample.format_kind.clone())
            .or_default()
            .push(elapsed_ms);

        let is_type_ok = decision.doc_type == sample.expected_type;
        if is_type_ok {
            type_correct += 1;
        }

        if let Some(exp_v) = &sample.expected_vendor {
            vendor_total += 1;
            if let Some(got_v) = &decision.fields.vendor
                && normalize_vendor(got_v) == normalize_vendor(exp_v)
            {
                vendor_exact += 1;
            }
        }

        if let Some(exp_a) = sample.expected_amount_minor {
            amount_total += 1;
            if let Some(got_a) = &decision.fields.amount
                && got_a.minor_units == exp_a
                && sample.expected_currency == Some(got_a.currency)
            {
                amount_exact += 1;
            }
        }

        if let Some(exp_d) = &sample.expected_date_iso {
            date_total += 1;
            if decision.fields.date_iso.as_deref() == Some(exp_d.as_str()) {
                date_exact += 1;
            }
        }

        let bin_idx = ((decision.calibrated_confidence * 10.0).floor() as usize).min(9);
        bins[bin_idx].0 += 1;
        bins[bin_idx].1 += decision.calibrated_confidence as f64;
        if is_type_ok {
            bins[bin_idx].2 += 1;
        }

        match decision.disposition {
            RouteDisposition::AutoFile => {
                auto_total += 1;
                let fields_ok = sample.expected_amount_minor.is_none_or(|exp| {
                    decision
                        .fields
                        .amount
                        .as_ref()
                        .is_some_and(|a| a.minor_units == exp)
                }) && sample
                    .expected_date_iso
                    .as_deref()
                    .is_none_or(|exp| decision.fields.date_iso.as_deref() == Some(exp));

                if is_type_ok && fields_ok && !sample.expect_not_sure {
                    auto_correct += 1;
                } else if error_examples.len() < 10 {
                    error_examples.push(format!(
                        "FALSE_AUTO {}: expected {:?} ({:?}, {:?}), got {:?} ({:?}, {:?}) conf={:.2}",
                        sample.rel_path,
                        sample.expected_type,
                        sample.expected_amount_minor,
                        sample.expected_date_iso,
                        decision.doc_type,
                        decision.fields.amount.as_ref().map(|a| a.minor_units),
                        decision.fields.date_iso,
                        decision.calibrated_confidence,
                    ));
                }
            }
            RouteDisposition::NotSure => {
                not_sure_count += 1;
            }
        }

        if idx % 25 == 0
            && let Ok(ws) = memory::process_tree_working_set_bytes(std::process::id())
        {
            peak_ram_mb = peak_ram_mb.max(ws as f64 / (1024.0 * 1024.0));
        }
    }

    if let Ok(ws) = memory::process_tree_working_set_bytes(std::process::id()) {
        peak_ram_mb = peak_ram_mb.max(ws as f64 / (1024.0 * 1024.0));
    }

    all_latencies_ms.sort_by(f64::total_cmp);
    let total = samples.len().max(1);

    let calibration_bins = bins
        .into_iter()
        .enumerate()
        .filter(|(_, (c, _, _))| *c > 0)
        .map(|(i, (c, sum_conf, hits))| CalibrationBin {
            bin_range: format!("{:.1}-{:.1}", i as f64 / 10.0, (i + 1) as f64 / 10.0),
            count: c,
            avg_confidence: sum_conf / c as f64,
            empirical_accuracy: hits as f64 / c as f64,
        })
        .collect();

    let latency_by_format = by_format
        .into_iter()
        .map(|(k, mut v)| {
            v.sort_by(f64::total_cmp);
            FormatLatency {
                format_kind: k,
                count: v.len(),
                p50_ms: percentile(&v, 0.50),
                p95_ms: percentile(&v, 0.95),
            }
        })
        .collect();

    let metrics = EvalMetrics {
        milestone: "M1".to_string(),
        generated_at: Utc::now().to_rfc3339(),
        corpus_size: samples.len(),
        type_accuracy: Some(type_correct as f64 / total as f64),
        vendor_exact_match: Some(if vendor_total > 0 {
            vendor_exact as f64 / vendor_total as f64
        } else {
            1.0
        }),
        amount_exact_match: Some(if amount_total > 0 {
            amount_exact as f64 / amount_total as f64
        } else {
            1.0
        }),
        date_exact_match: Some(if date_total > 0 {
            date_exact as f64 / date_total as f64
        } else {
            1.0
        }),
        auto_file_precision: Some(if auto_total > 0 {
            auto_correct as f64 / auto_total as f64
        } else {
            0.0
        }),
        auto_file_coverage: Some(auto_total as f64 / total as f64),
        not_sure_rate: Some(not_sure_count as f64 / total as f64),
        p50_latency_ms: Some(percentile(&all_latencies_ms, 0.50)),
        p95_latency_ms: Some(percentile(&all_latencies_ms, 0.95)),
        peak_ram_mb: Some(peak_ram_mb),
        note: format!(
            "M1 rules + Windows.Media.Ocr + pdfium-render baseline ({} degraded files = {:.1}%; missing OS OCR packs: {:?})",
            degraded_count,
            (degraded_count as f64 / total as f64) * 100.0,
            missing_target_ocr_languages
        ),
    };

    Ok(EvalRunOutput {
        metrics,
        degraded_count,
        available_ocr_languages,
        missing_target_ocr_languages,
        calibration_bins,
        latency_by_format,
        error_examples,
    })
}

pub fn write_baseline_json(path: &Path, metrics: &EvalMetrics) -> Result<(), String> {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(metrics).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}
