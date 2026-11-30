pub mod generator;
pub mod runner;

use std::fs;
use std::path::Path;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum EvalError {
    #[error("Failed reading baseline file: {0}")]
    Io(#[from] std::io::Error),
    #[error("Failed parsing baseline JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Evaluation regression or threshold failure: {0}")]
    GateFailed(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalMetrics {
    pub milestone: String,
    pub generated_at: String,
    pub corpus_size: usize,
    pub type_accuracy: Option<f64>,
    pub vendor_exact_match: Option<f64>,
    pub amount_exact_match: Option<f64>,
    pub date_exact_match: Option<f64>,
    pub auto_file_precision: Option<f64>,
    pub auto_file_coverage: Option<f64>,
    pub not_sure_rate: Option<f64>,
    pub p50_latency_ms: Option<f64>,
    pub p95_latency_ms: Option<f64>,
    pub peak_ram_mb: Option<f64>,
    pub note: String,
}

impl EvalMetrics {
    pub fn m0_skeleton(peak_ram_mb: Option<f64>) -> Self {
        Self {
            milestone: "M0".to_string(),
            generated_at: Utc::now().to_rfc3339(),
            corpus_size: 0,
            type_accuracy: None,
            vendor_exact_match: None,
            amount_exact_match: None,
            date_exact_match: None,
            auto_file_precision: None,
            auto_file_coverage: None,
            not_sure_rate: None,
            p50_latency_ms: None,
            p95_latency_ms: None,
            peak_ram_mb,
            note: "M0 skeleton: synthetic 600-file eval corpus and PDF/OCR baseline are scheduled for M1."
                .to_string(),
        }
    }

    pub fn format_table(&self) -> String {
        let fmt_pct = |v: Option<f64>| match v {
            Some(x) => format!("{:.2}%", x * 100.0),
            None => "N/A".to_string(),
        };
        let fmt_num = |v: Option<f64>, unit: &str| match v {
            Some(x) => format!("{x:.2} {unit}"),
            None => "N/A".to_string(),
        };

        [
            format!("=== Eval Report ({}) ===", self.milestone),
            format!("Corpus size         : {}", self.corpus_size),
            format!("Type accuracy       : {}", fmt_pct(self.type_accuracy)),
            format!("Vendor exact-match  : {}", fmt_pct(self.vendor_exact_match)),
            format!("Amount exact-match  : {}", fmt_pct(self.amount_exact_match)),
            format!("Date exact-match    : {}", fmt_pct(self.date_exact_match)),
            format!(
                "Auto-file precision : {}",
                fmt_pct(self.auto_file_precision)
            ),
            format!("Auto-file coverage  : {}", fmt_pct(self.auto_file_coverage)),
            format!("Not-sure rate       : {}", fmt_pct(self.not_sure_rate)),
            format!(
                "Latency p50 / p95   : {} / {}",
                fmt_num(self.p50_latency_ms, "ms"),
                fmt_num(self.p95_latency_ms, "ms")
            ),
            format!("Peak working set    : {}", fmt_num(self.peak_ram_mb, "MB")),
            format!("Note                : {}", self.note),
        ]
        .join("\n")
    }

    /// Enforces section 9 CI thresholds against `eval/baseline.json`.
    pub fn check_against_baseline(&self, baseline_path: &Path) -> Result<(), EvalError> {
        if self.corpus_size == 0 {
            return Ok(());
        }
        if let Some(prec) = self.auto_file_precision
            && prec < 0.98
        {
            return Err(EvalError::GateFailed(format!(
                "auto-file precision {:.2}% is below 98.00%",
                prec * 100.0
            )));
        }
        if baseline_path.exists() {
            let base: EvalMetrics = serde_json::from_str(&fs::read_to_string(baseline_path)?)?;
            let pairs = [
                ("type_accuracy", self.type_accuracy, base.type_accuracy),
                (
                    "vendor_exact_match",
                    self.vendor_exact_match,
                    base.vendor_exact_match,
                ),
                (
                    "amount_exact_match",
                    self.amount_exact_match,
                    base.amount_exact_match,
                ),
                (
                    "date_exact_match",
                    self.date_exact_match,
                    base.date_exact_match,
                ),
                (
                    "auto_file_precision",
                    self.auto_file_precision,
                    base.auto_file_precision,
                ),
                (
                    "auto_file_coverage",
                    self.auto_file_coverage,
                    base.auto_file_coverage,
                ),
            ];
            for (name, cur, prev) in pairs {
                if let (Some(c), Some(p)) = (cur, prev)
                    && (p - c) > 0.01
                {
                    return Err(EvalError::GateFailed(format!(
                        "{name} regressed from {:.2}% to {:.2}% (> 1 point)",
                        p * 100.0,
                        c * 100.0
                    )));
                }
            }
        }
        Ok(())
    }
}
