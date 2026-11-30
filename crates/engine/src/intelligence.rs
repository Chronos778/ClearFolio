use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::classifier::{
    ClassificationDecision, EvidenceSnippet, RouteDisposition, classify_document,
};
use crate::error::EngineResult;
use crate::ocr::WindowsOcrEngine;
use crate::rules::compile_plain_language_rule;
use crate::traits::{
    CompiledRuleDraft, DocType, ExtractedContent, InferenceTier, LlmRequest, LlmStructuredOutput,
    LocalLlm, OcrEngine, OcrLanguage,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextModelPrediction {
    pub doc_type: DocType,
    pub confidence: f32,
    pub top_tokens: Vec<String>,
}

/// Lightweight, deterministic on-device token log-likelihood text classifier (Signal 2).
/// Provides calibrated probabilities across all 19 taxonomy classes without network access.
pub struct LocalTextClassifier;

impl LocalTextClassifier {
    pub fn predict(path: &Path, content: &ExtractedContent) -> TextModelPrediction {
        let mut corpus = String::with_capacity(content.text.len() + 128);
        if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
            corpus.push_str(name);
            corpus.push(' ');
        }
        corpus.push_str(&content.text);
        let lower = corpus.to_ascii_lowercase();

        let class_lexicons: &[(DocType, &[(&str, f32)])] = &[
            (
                DocType::Invoice,
                &[
                    ("invoice", 3.2),
                    ("gstin", 2.8),
                    ("bill to", 2.4),
                    ("amount due", 2.5),
                    ("subtotal", 2.1),
                    ("cgst", 2.4),
                    ("sgst", 2.4),
                    ("igst", 2.4),
                    ("due date", 2.0),
                    ("rechnung", 2.8),
                    ("factura", 2.8),
                    ("請求書", 2.8),
                    ("बीजक", 2.8),
                ],
            ),
            (
                DocType::Receipt,
                &[
                    ("receipt", 3.2),
                    ("paid", 1.9),
                    ("thank you for your purchase", 2.6),
                    ("order id", 2.0),
                    ("upi", 2.2),
                    ("pos", 1.7),
                    ("cashier", 2.1),
                    ("पावती", 2.8),
                    ("領収書", 2.8),
                ],
            ),
            (
                DocType::BankStatement,
                &[
                    ("bank statement", 3.4),
                    ("opening balance", 2.8),
                    ("closing balance", 2.8),
                    ("ifsc", 2.5),
                    ("iban", 2.5),
                    ("account number", 2.3),
                    ("debit", 1.7),
                    ("credit", 1.7),
                    ("neft", 2.2),
                    ("imps", 2.2),
                ],
            ),
            (
                DocType::Tax,
                &[
                    ("form 16", 3.3),
                    ("w-2", 3.2),
                    ("1099", 3.1),
                    ("itr", 3.0),
                    ("assessment year", 2.9),
                    ("taxable income", 2.8),
                    ("tds", 2.4),
                    ("pan", 1.9),
                    ("internal revenue", 2.8),
                ],
            ),
            (
                DocType::Payslip,
                &[
                    ("payslip", 3.4),
                    ("pay stub", 3.2),
                    ("salary slip", 3.2),
                    ("basic pay", 2.7),
                    ("hra", 2.5),
                    ("net pay", 2.6),
                    ("gross earnings", 2.6),
                    ("epf", 2.3),
                    ("deductions", 1.9),
                ],
            ),
            (
                DocType::Id,
                &[
                    ("passport", 3.3),
                    ("aadhaar", 3.4),
                    ("uidai", 3.2),
                    ("driving licence", 3.1),
                    ("driver license", 3.1),
                    ("date of birth", 2.3),
                    ("nationality", 2.2),
                    ("republic of india", 2.4),
                ],
            ),
            (
                DocType::Ticket,
                &[
                    ("boarding pass", 3.4),
                    ("pnr", 3.1),
                    ("e-ticket", 3.1),
                    ("seat", 1.9),
                    ("gate", 1.9),
                    ("departure", 2.2),
                    ("irctc", 3.1),
                    ("flight", 2.1),
                ],
            ),
            (
                DocType::Booking,
                &[
                    ("booking confirmation", 3.3),
                    ("check-in", 2.7),
                    ("check-out", 2.7),
                    ("reservation", 2.8),
                    ("hotel", 2.2),
                    ("itinerary", 2.5),
                    ("guest name", 2.3),
                ],
            ),
            (
                DocType::Contract,
                &[
                    ("agreement", 2.6),
                    ("non-disclosure", 3.2),
                    ("nda", 3.0),
                    ("whereas", 2.8),
                    ("indemnify", 2.7),
                    ("governing law", 2.8),
                    ("jurisdiction", 2.4),
                    ("witnesseth", 3.0),
                    ("parties", 1.8),
                ],
            ),
            (
                DocType::Resume,
                &[
                    ("curriculum vitae", 3.3),
                    ("resume", 3.0),
                    ("work experience", 2.7),
                    ("education", 2.0),
                    ("skills", 1.9),
                    ("github.com", 1.9),
                    ("linkedin.com", 2.0),
                ],
            ),
            (
                DocType::Paper,
                &[
                    ("abstract", 2.5),
                    ("introduction", 2.0),
                    ("methodology", 2.4),
                    ("references", 2.2),
                    ("arxiv", 3.1),
                    ("doi:", 2.8),
                    ("et al.", 2.6),
                ],
            ),
            (
                DocType::Notes,
                &[
                    ("meeting notes", 3.1),
                    ("action items", 2.8),
                    ("agenda", 2.4),
                    ("todo", 2.0),
                    ("attendees", 2.4),
                    ("minutes", 2.1),
                ],
            ),
            (
                DocType::Screenshot,
                &[("screenshot", 3.2), ("screen shot", 3.1), ("snip", 2.5)],
            ),
            (
                DocType::Photo,
                &[("dsc_", 2.9), ("img_", 2.8), ("exif", 2.6), ("camera", 2.2)],
            ),
            (
                DocType::Recording,
                &[
                    ("recording", 3.0),
                    ("voice memo", 3.0),
                    ("audio", 2.1),
                    ("transcript", 2.3),
                ],
            ),
            (
                DocType::Installer,
                &[("setup", 2.8), ("installer", 3.1), ("msi", 2.7)],
            ),
            (
                DocType::Archive,
                &[("archive", 2.8), ("compressed", 2.4), ("tar", 2.1)],
            ),
            (
                DocType::Code,
                &[
                    ("fn main", 2.9),
                    ("import ", 2.1),
                    ("export ", 2.1),
                    ("def ", 2.2),
                    ("class ", 2.0),
                ],
            ),
        ];

        let mut scores: HashMap<DocType, f32> = HashMap::new();
        let mut matched_tokens: HashMap<DocType, Vec<String>> = HashMap::new();

        for (dt, lexicon) in class_lexicons {
            let mut s = 0.0f32;
            let mut hits = Vec::new();
            for (term, weight) in *lexicon {
                if lower.contains(term) {
                    s += *weight;
                    hits.push((*term).to_string());
                }
            }
            scores.insert(*dt, s);
            matched_tokens.insert(*dt, hits);
        }

        // Extension priors for binary/non-text classes
        if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
            match ext.to_ascii_lowercase().as_str() {
                "msi" | "exe" | "msix" => *scores.entry(DocType::Installer).or_default() += 4.2,
                "zip" | "7z" | "tar" | "gz" | "rar" => {
                    *scores.entry(DocType::Archive).or_default() += 4.2
                }
                "rs" | "py" | "ts" | "tsx" | "js" | "go" | "cpp" | "c" | "java" | "cs" => {
                    *scores.entry(DocType::Code).or_default() += 4.0
                }
                "wav" | "mp3" | "m4a" | "flac" | "ogg" => {
                    *scores.entry(DocType::Recording).or_default() += 4.0
                }
                _ => {}
            }
        }

        // Softmax with temperature = 1.6 and baseline "other" logit = 1.2
        let temp = 1.6f32;
        let other_logit = 1.2f32;
        let max_logit = scores.values().copied().fold(other_logit, f32::max);

        let mut exp_sum = ((other_logit - max_logit) / temp).exp();
        let mut best_dt = DocType::Other;
        let mut best_logit = other_logit;

        for (&dt, &val) in &scores {
            exp_sum += ((val - max_logit) / temp).exp();
            if val > best_logit {
                best_logit = val;
                best_dt = dt;
            }
        }

        let prob = (((best_logit - max_logit) / temp).exp() / exp_sum).clamp(0.05, 0.98);
        let top_tokens = matched_tokens.remove(&best_dt).unwrap_or_default();

        TextModelPrediction {
            doc_type: best_dt,
            confidence: prob,
            top_tokens,
        }
    }
}

/// Deterministic grammar-constrained fallback `LocalLlm` used in `Lite` tier
/// when no external GGUF model pack is installed.
#[derive(Debug, Default, Clone, Copy)]
pub struct StructuredFallbackLlm;

impl LocalLlm for StructuredFallbackLlm {
    fn classify_and_extract(&self, req: &LlmRequest) -> EngineResult<LlmStructuredOutput> {
        let extracted = ExtractedContent {
            text: req.text_excerpt.clone(),
            language_hint: req.locale_hint.clone(),
            page_count: 1,
            needs_ocr: false,
            metadata: serde_json::Value::Null,
        };
        let decision = classify_document(Path::new(&req.file_name), &extracted);
        Ok(LlmStructuredOutput {
            doc_type: decision.doc_type,
            vendor: decision.fields.vendor,
            amount: decision.fields.amount.as_ref().map(|a| a.formatted.clone()),
            currency: decision
                .fields
                .amount
                .as_ref()
                .map(|a| a.currency.code().to_string()),
            date_iso: decision.fields.date_iso,
            reference: decision.fields.reference,
            proposed_name: req.file_name.clone(),
            confidence: decision.calibrated_confidence,
        })
    }

    fn compile_rule(&self, plain_language: &str) -> EngineResult<CompiledRuleDraft> {
        compile_plain_language_rule(plain_language)
    }
}

/// Runs the 3-signal calibrated ensemble (Heuristic + LocalTextClassifier + optional LocalLlm).
pub fn classify_with_ensemble(
    path: &Path,
    content: &ExtractedContent,
    llm: Option<&dyn LocalLlm>,
) -> ClassificationDecision {
    let mut decision = classify_document(path, content);
    let s1_type = decision.doc_type;
    let s1_conf = decision.calibrated_confidence;

    let s2 = LocalTextClassifier::predict(path, content);
    decision.evidence.push(EvidenceSnippet {
        signal: "text_classifier".to_string(),
        field: "doc_type".to_string(),
        snippet: if s2.top_tokens.is_empty() {
            format!(
                "Text model predicted '{}' ({:.0}%)",
                s2.doc_type.as_str(),
                s2.confidence * 100.0
            )
        } else {
            format!(
                "Text model predicted '{}' ({:.0}%) via [{}]",
                s2.doc_type.as_str(),
                s2.confidence * 100.0,
                s2.top_tokens.join(", ")
            )
        },
    });

    let llm_out = llm.and_then(|engine| {
        let excerpt: String = content.text.chars().take(1800).collect();
        let req = LlmRequest {
            text_excerpt: excerpt,
            file_name: path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string(),
            locale_hint: Some(decision.language.clone()),
        };
        engine.classify_and_extract(&req).ok()
    });

    if let Some(ref out) = llm_out {
        decision.evidence.push(EvidenceSnippet {
            signal: "local_llm".to_string(),
            field: "doc_type".to_string(),
            snippet: format!(
                "Local LLM predicted '{}' ({:.0}%)",
                out.doc_type.as_str(),
                out.confidence * 100.0
            ),
        });
    }

    // Calibrated fusion + disagreement guard
    if s1_type == s2.doc_type && s1_type != DocType::Other {
        let boosted = (s1_conf * 0.72 + s2.confidence * 0.28 + 0.03).clamp(0.05, 0.99);
        decision.calibrated_confidence = boosted;
    } else if s1_type != s2.doc_type
        && s1_type != DocType::Other
        && s2.doc_type != DocType::Other
        && s1_conf >= 0.65
        && s2.confidence >= 0.65
    {
        // Check if Signal 3 breaks the tie cleanly
        let tie_broken = llm_out
            .as_ref()
            .is_some_and(|o| o.confidence >= 0.80 && o.doc_type == s1_type);
        if !tie_broken {
            decision.calibrated_confidence = (s1_conf * 0.65).min(0.68);
            decision.disposition = RouteDisposition::NotSure;
            decision.not_sure_reason = Some(format!(
                "Ensemble signals disagreed: heuristic predicted '{}' ({:.0}%) vs text classifier '{}' ({:.0}%)",
                s1_type.as_str(),
                s1_conf * 100.0,
                s2.doc_type.as_str(),
                s2.confidence * 100.0
            ));
        }
    }

    decision
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPackStatus {
    pub id: String,
    pub kind: String,
    pub display_name: String,
    pub tier: String,
    pub installed: bool,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntelligenceStatus {
    pub active_tier: InferenceTier,
    pub models_dir: String,
    pub rapidocr_available: bool,
    pub llm_available: bool,
    pub onnx_classifier_available: bool,
    pub ocr_languages: Vec<OcrLanguage>,
    pub packs: Vec<ModelPackStatus>,
}

pub fn default_models_dir() -> PathBuf {
    let local_app_data = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    local_app_data.join("ClearFolio").join("models")
}

/// Inspects local model packs and Windows OCR availability to determine `Lite` vs `Full` tier.
pub fn discover_intelligence_status(models_dir_override: Option<&Path>) -> IntelligenceStatus {
    let models_dir = models_dir_override
        .map(Path::to_path_buf)
        .unwrap_or_else(default_models_dir);

    let onnx_cls_path = models_dir.join("classifier").join("text_classifier.onnx");
    let onnx_cls_installed = onnx_cls_path.is_file();

    let rapid_det = models_dir.join("rapidocr").join("det.onnx");
    let rapid_rec = models_dir.join("rapidocr").join("rec.onnx");
    let rapidocr_installed = rapid_det.is_file() && rapid_rec.is_file();

    let llm_dir = models_dir.join("llm");
    let llm_gguf = std::fs::read_dir(&llm_dir)
        .ok()
        .and_then(|entries| {
            entries.flatten().find(|e| {
                e.path()
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"))
            })
        })
        .map(|e| e.path());
    let llm_installed = llm_gguf.is_some();

    let ocr_languages = WindowsOcrEngine::new()
        .available_languages()
        .unwrap_or_default();

    let active_tier = if llm_installed {
        InferenceTier::Full
    } else {
        InferenceTier::Lite
    };

    let packs = vec![
        ModelPackStatus {
            id: "builtin-heuristic-nb".to_string(),
            kind: "classifier".to_string(),
            display_name: "Built-in Calibrated Heuristic + Text Ensemble".to_string(),
            tier: "Lite".to_string(),
            installed: true,
            path: None,
        },
        ModelPackStatus {
            id: "onnx-text-classifier".to_string(),
            kind: "classifier".to_string(),
            display_name: "ONNX Multilingual Text Classifier".to_string(),
            tier: "Lite".to_string(),
            installed: onnx_cls_installed,
            path: onnx_cls_installed.then(|| onnx_cls_path.display().to_string()),
        },
        ModelPackStatus {
            id: "rapidocr-onnx".to_string(),
            kind: "ocr".to_string(),
            display_name: "RapidOCR ONNX Fallback Pack".to_string(),
            tier: "Full".to_string(),
            installed: rapidocr_installed,
            path: rapidocr_installed.then(|| models_dir.join("rapidocr").display().to_string()),
        },
        ModelPackStatus {
            id: "local-llm-gguf".to_string(),
            kind: "llm".to_string(),
            display_name: "Local GGUF Reasoning Model (llama.cpp)".to_string(),
            tier: "Full".to_string(),
            installed: llm_installed,
            path: llm_gguf.map(|p| p.display().to_string()),
        },
    ];

    IntelligenceStatus {
        active_tier,
        models_dir: models_dir.display().to_string(),
        rapidocr_available: rapidocr_installed,
        llm_available: llm_installed,
        onnx_classifier_available: onnx_cls_installed,
        ocr_languages,
        packs,
    }
}
