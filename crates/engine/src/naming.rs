use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::classifier::ClassificationDecision;
use crate::sanitiser::sanitise_component;
use crate::traits::DocType;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DatePosition {
    End,
    Start,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaseStyle {
    Preserve,
    Title,
    Lower,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamingConfig {
    pub separator: String,
    pub date_position: DatePosition,
    pub case_style: CaseStyle,
    pub max_stem_chars: usize,
}

impl Default for NamingConfig {
    fn default() -> Self {
        Self {
            separator: " - ".to_string(),
            date_position: DatePosition::End,
            case_style: CaseStyle::Preserve,
            max_stem_chars: 140,
        }
    }
}

fn doc_type_label(dt: DocType) -> &'static str {
    match dt {
        DocType::Invoice => "Invoice",
        DocType::Receipt => "Receipt",
        DocType::BankStatement => "Bank Statement",
        DocType::Tax => "Tax",
        DocType::Payslip => "Payslip",
        DocType::Id => "ID",
        DocType::Ticket => "Ticket",
        DocType::Booking => "Booking",
        DocType::Contract => "Contract",
        DocType::Resume => "Resume",
        DocType::Paper => "Paper",
        DocType::Notes => "Notes",
        DocType::Screenshot => "Screenshot",
        DocType::Photo => "Photo",
        DocType::Recording => "Recording",
        DocType::Installer => "Installer",
        DocType::Archive => "Archive",
        DocType::Code => "Code",
        DocType::Other => "Document",
    }
}

/// Formats a safe, grounded target filename (`"Vendor - Type - Amount - 2026-11-09.pdf"`).
pub fn build_target_filename(
    original_path: &Path,
    decision: &ClassificationDecision,
    cfg: &NamingConfig,
) -> String {
    let ext = original_path
        .extension()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(|s| format!(".{s}"))
        .unwrap_or_default();

    let vendor = decision.fields.vendor.as_deref();
    let kind = doc_type_label(decision.doc_type);
    let amount = decision
        .fields
        .amount
        .as_ref()
        .map(|a| a.formatted.as_str());
    let date = decision.fields.date_iso.as_deref();

    let mut parts: Vec<String> = Vec::new();
    if cfg.date_position == DatePosition::Start
        && let Some(d) = date
    {
        parts.push(d.to_string());
    }
    if let Some(v) = vendor {
        parts.push(v.to_string());
    }
    parts.push(kind.to_string());
    if let Some(a) = amount {
        parts.push(a.to_string());
    }
    if cfg.date_position == DatePosition::End
        && let Some(d) = date
    {
        parts.push(d.to_string());
    }

    if parts.len() == 1
        && let Some(stem) = original_path.file_stem().and_then(|s| s.to_str())
        && !stem.trim().is_empty()
    {
        parts.push(stem.trim().to_string());
    }

    let mut stem = parts.join(&cfg.separator);
    match cfg.case_style {
        CaseStyle::Preserve => {}
        CaseStyle::Lower => stem = stem.to_lowercase(),
        CaseStyle::Title => {
            stem = stem
                .split_whitespace()
                .map(|w| {
                    let mut chars = w.chars();
                    match chars.next() {
                        Some(first) => {
                            format!("{}{}", first.to_uppercase(), chars.as_str().to_lowercase())
                        }
                        None => String::new(),
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
        }
    }

    if stem.chars().count() > cfg.max_stem_chars {
        stem = stem.chars().take(cfg.max_stem_chars).collect();
    }

    sanitise_component(&format!("{stem}{ext}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classifier::{
        ClassificationDecision, Currency, ExtractedAmount, ExtractedFields, RouteDisposition,
    };

    #[test]
    fn formats_invoice_name_and_sanitises() {
        let decision = ClassificationDecision {
            doc_type: DocType::Invoice,
            language: "en".to_string(),
            fields: ExtractedFields {
                vendor: Some("Acme:Cloud/India".to_string()),
                amount: Some(ExtractedAmount {
                    currency: Currency::Inr,
                    formatted: "₹1,23,456.00".to_string(),
                    raw_match: "₹1,23,456.00".to_string(),
                    minor_units: 12_345_600,
                }),
                date_iso: Some("2026-11-09".to_string()),
                date_raw: Some("09/11/2026".to_string()),
                date_ambiguous: false,
                reference: None,
            },
            raw_score: 0.9,
            calibrated_confidence: 0.95,
            disposition: RouteDisposition::AutoFile,
            not_sure_reason: None,
            evidence: vec![],
        };
        let out = build_target_filename(
            Path::new("scan001.pdf"),
            &decision,
            &NamingConfig::default(),
        );
        assert_eq!(
            out,
            "Acme_Cloud_India - Invoice - ₹1,23,456.00 - 2026-11-09.pdf"
        );
    }
}
