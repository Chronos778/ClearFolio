use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::classifier::{ClassificationDecision, EvidenceSnippet, RouteDisposition};
use crate::db::UserRuleRecord;
use crate::error::{EngineError, EngineResult};
use crate::sanitiser::sanitise_component;
use crate::traits::{CompiledRuleDraft, DocType, ExtractedContent};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuleDisposition {
    AutoFile,
    NotSure,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuleSpec {
    pub doc_type: Option<DocType>,
    pub vendor_contains: Option<String>,
    pub text_contains: Option<String>,
    pub filename_contains: Option<String>,
    pub extension: Option<String>,
    pub min_amount_minor: Option<i64>,
    pub max_amount_minor: Option<i64>,
    pub action_dest_subdir: Option<String>,
    pub action_name_template: Option<String>,
    pub action_doc_type: Option<DocType>,
    pub action_disposition: Option<RuleDisposition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleMatchResult {
    pub rule_id: String,
    pub rule_name: String,
    pub dest_subdir: Option<String>,
    pub name_template: Option<String>,
}

fn parse_doc_type_mention(lower: &str) -> Option<DocType> {
    let pairs: &[(&[&str], DocType)] = &[
        (&["invoice", "invoices", "bill", "bills"], DocType::Invoice),
        (&["receipt", "receipts"], DocType::Receipt),
        (
            &["bank statement", "bank statements", "statement"],
            DocType::BankStatement,
        ),
        (
            &["tax", "taxes", "w-2", "1099", "itr", "form 16"],
            DocType::Tax,
        ),
        (
            &["payslip", "payslips", "salary slip", "pay stub"],
            DocType::Payslip,
        ),
        (
            &["passport", "aadhaar", "driver license", "id card"],
            DocType::Id,
        ),
        (&["ticket", "tickets", "boarding pass"], DocType::Ticket),
        (
            &["booking", "bookings", "reservation", "itinerary"],
            DocType::Booking,
        ),
        (
            &["contract", "contracts", "agreement", "nda"],
            DocType::Contract,
        ),
        (&["resume", "resumes", "cv"], DocType::Resume),
        (&["paper", "papers", "research paper"], DocType::Paper),
        (&["note", "notes", "meeting notes"], DocType::Notes),
        (&["screenshot", "screenshots"], DocType::Screenshot),
        (&["photo", "photos", "picture", "pictures"], DocType::Photo),
        (
            &["recording", "recordings", "voice memo", "audio"],
            DocType::Recording,
        ),
        (&["installer", "installers", "setup"], DocType::Installer),
        (&["archive", "archives", "zip"], DocType::Archive),
        (&["code", "source code", "script"], DocType::Code),
    ];
    for (needles, dt) in pairs {
        if needles.iter().any(|n| contains_word(lower, n)) {
            return Some(*dt);
        }
    }
    None
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    if needle.contains(' ') {
        return haystack.contains(needle);
    }
    haystack
        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
        .any(|tok| tok == needle)
}

fn extract_quoted_or_clause(text: &str, markers: &[&str], stop_words: &[&str]) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    for marker in markers {
        if let Some(idx) = lower.find(marker) {
            let after = text[idx + marker.len()..].trim_start();
            if after.starts_with('"') || after.starts_with('\'') {
                let quote = after.chars().next().unwrap_or('"');
                if let Some(end) = after[1..].find(quote) {
                    let val = after[1..1 + end].trim();
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
            let after_lower = after.to_ascii_lowercase();
            let mut end_idx = after.len();
            for stop in stop_words {
                if let Some(pos) = after_lower.find(stop)
                    && pos < end_idx
                {
                    end_idx = pos;
                }
            }
            for punct in [';', ',', '.'] {
                if let Some(pos) = after.find(punct)
                    && pos < end_idx
                {
                    end_idx = pos;
                }
            }
            let val = after[..end_idx].trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

fn parse_amount_threshold(lower: &str, markers: &[&str]) -> Option<i64> {
    for marker in markers {
        if let Some(idx) = lower.find(marker) {
            let after = lower[idx + marker.len()..].trim_start();
            let cleaned: String = after
                .chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(|c| c.is_ascii_digit() || *c == ',' || *c == '.')
                .filter(|c| *c != ',')
                .collect();
            if !cleaned.is_empty()
                && let Ok(val) = cleaned.parse::<f64>()
                && val >= 0.0
            {
                return Some((val * 100.0).round() as i64);
            }
        }
    }
    None
}

fn parse_extension_mention(lower: &str) -> Option<String> {
    for tok in lower.split_whitespace() {
        let trimmed = tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '.');
        if let Some(ext) = trimmed.strip_prefix('.')
            && !ext.is_empty()
            && ext.len() <= 8
            && ext.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return Some(ext.to_ascii_lowercase());
        }
    }
    None
}

/// Deterministically compiles a plain-language user rule into a structured `RuleSpec`.
pub fn compile_plain_language_rule(plain_language: &str) -> EngineResult<CompiledRuleDraft> {
    let trimmed = plain_language.trim();
    if trimmed.is_empty() {
        return Err(EngineError::actionable(
            "E_EMPTY_RULE",
            "Rule description cannot be empty.",
            "No plain-language rule text was provided.",
            "Enter a rule such as: Move invoices from Acme Corp over 10000 to Finance/Invoices/Acme",
        ));
    }

    let lower = trimmed.to_ascii_lowercase();
    let mut spec = RuleSpec {
        doc_type: parse_doc_type_mention(&lower),
        vendor_contains: extract_quoted_or_clause(
            trimmed,
            &["from ", "vendor ", "by "],
            &[
                " over ",
                " above ",
                " under ",
                " below ",
                " to ",
                " in ",
                " into ",
                " containing ",
                " with ",
                " send ",
                " never ",
            ],
        ),
        text_contains: extract_quoted_or_clause(
            trimmed,
            &["containing ", "contains ", "mentioning "],
            &[" to ", " in ", " into ", " send ", " never ", " rename "],
        ),
        filename_contains: extract_quoted_or_clause(
            trimmed,
            &["named ", "filename contains ", "file name contains "],
            &[" to ", " in ", " into ", " send ", " never "],
        ),
        extension: parse_extension_mention(&lower),
        min_amount_minor: parse_amount_threshold(
            &lower,
            &["over ", "above ", "greater than ", "> "],
        ),
        max_amount_minor: parse_amount_threshold(&lower, &["under ", "below ", "less than ", "< "]),
        ..Default::default()
    };

    if lower.contains("never auto-file")
        || lower.contains("never auto file")
        || lower.contains("send to not sure")
        || lower.contains("always review")
        || lower.contains("mark as not sure")
    {
        spec.action_disposition = Some(RuleDisposition::NotSure);
    } else if lower.contains("always auto-file") || lower.contains("auto-file") {
        spec.action_disposition = Some(RuleDisposition::AutoFile);
    }

    if lower.contains("rename ") {
        if let Some(tpl) = extract_quoted_or_clause(
            trimmed,
            &[" to "],
            &[" in ", " into ", " and put ", " and move "],
        ) {
            spec.action_name_template = Some(tpl);
        }
    } else if let Some(dest) = extract_quoted_or_clause(
        trimmed,
        &[" into ", " to folder ", " to ", " in folder ", " in "],
        &[" and rename ", " and never ", " never "],
    ) {
        let dest_lower = dest.to_ascii_lowercase();
        if dest_lower != "not sure" && dest_lower != "review" {
            let cleaned = dest.replace('\\', "/").trim_matches('/').to_string();
            if !cleaned.is_empty() {
                spec.action_dest_subdir = Some(cleaned);
            }
        }
    }

    if spec.extension.is_none() && contains_word(&lower, "pdf") || contains_word(&lower, "pdfs") {
        spec.extension = Some("pdf".to_string());
    }

    if spec.doc_type.is_none()
        && spec.vendor_contains.is_none()
        && spec.text_contains.is_none()
        && spec.filename_contains.is_none()
        && spec.extension.is_none()
        && spec.min_amount_minor.is_none()
        && spec.max_amount_minor.is_none()
    {
        return Err(EngineError::actionable(
            "E_RULE_NO_CONDITION",
            "Could not extract any matching condition from the rule.",
            format!("Input was: '{trimmed}'"),
            "Include at least a document type (e.g. 'invoices'), vendor ('from Acme'), extension ('.log'), or phrase ('containing \"NDA\"').",
        ));
    }

    if spec.action_dest_subdir.is_none()
        && spec.action_name_template.is_none()
        && spec.action_disposition.is_none()
        && spec.action_doc_type.is_none()
    {
        return Err(EngineError::actionable(
            "E_RULE_NO_ACTION",
            "Could not extract an action from the rule.",
            format!("Input was: '{trimmed}'"),
            "Specify an action such as 'to Finance/Invoices', 'rename to ...', or 'send to Not Sure'.",
        ));
    }

    let rule_json = serde_json::to_value(&spec).map_err(|e| EngineError::Io {
        context: "serializing compiled rule".to_string(),
        source: std::io::Error::other(e.to_string()),
    })?;

    Ok(CompiledRuleDraft {
        description: trimmed.to_string(),
        rule_json,
    })
}

fn rule_matches(
    spec: &RuleSpec,
    path: &Path,
    extracted: &ExtractedContent,
    decision: &ClassificationDecision,
) -> bool {
    if let Some(dt) = spec.doc_type
        && decision.doc_type != dt
    {
        return false;
    }

    if let Some(ref vendor_q) = spec.vendor_contains {
        let q = vendor_q.to_ascii_lowercase();
        let vendor_hit = decision
            .fields
            .vendor
            .as_ref()
            .is_some_and(|v| v.to_ascii_lowercase().contains(&q));
        let text_hit = extracted.text.to_ascii_lowercase().contains(&q);
        if !vendor_hit && !text_hit {
            return false;
        }
    }

    if let Some(ref text_q) = spec.text_contains {
        let q = text_q.to_ascii_lowercase();
        if !extracted.text.to_ascii_lowercase().contains(&q) {
            return false;
        }
    }

    if let Some(ref fn_q) = spec.filename_contains {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !name.contains(&fn_q.to_ascii_lowercase()) {
            return false;
        }
    }

    if let Some(ref ext_q) = spec.extension {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if ext != ext_q.trim_start_matches('.').to_ascii_lowercase() {
            return false;
        }
    }

    if let Some(min_amt) = spec.min_amount_minor {
        let Some(ref amt) = decision.fields.amount else {
            return false;
        };
        if amt.minor_units < min_amt {
            return false;
        }
    }

    if let Some(max_amt) = spec.max_amount_minor {
        let Some(ref amt) = decision.fields.amount else {
            return false;
        };
        if amt.minor_units > max_amt {
            return false;
        }
    }

    true
}

/// Evaluates enabled user rules in priority order against a classified document.
pub fn evaluate_user_rules(
    rules: &[UserRuleRecord],
    path: &Path,
    extracted: &ExtractedContent,
    decision: &mut ClassificationDecision,
) -> Option<RuleMatchResult> {
    for rule in rules {
        if !rule.enabled {
            continue;
        }
        let Ok(spec) = serde_json::from_str::<RuleSpec>(&rule.rule_json) else {
            continue;
        };
        if !rule_matches(&spec, path, extracted, decision) {
            continue;
        }

        if let Some(new_dt) = spec.action_doc_type {
            decision.doc_type = new_dt;
        }
        if let Some(disp) = spec.action_disposition {
            match disp {
                RuleDisposition::AutoFile => {
                    decision.disposition = RouteDisposition::AutoFile;
                    decision.not_sure_reason = None;
                    decision.calibrated_confidence = decision.calibrated_confidence.max(0.95);
                }
                RuleDisposition::NotSure => {
                    decision.disposition = RouteDisposition::NotSure;
                    decision.not_sure_reason = Some(format!("Matched user rule: {}", rule.name));
                }
            }
        }
        decision.evidence.push(EvidenceSnippet {
            signal: "user_rule".to_string(),
            field: "rule".to_string(),
            snippet: format!("Matched rule '{}': {}", rule.name, rule.plain_language),
        });

        return Some(RuleMatchResult {
            rule_id: rule.id.clone(),
            rule_name: rule.name.clone(),
            dest_subdir: spec.action_dest_subdir,
            name_template: spec.action_name_template,
        });
    }
    None
}

/// Renders a rule filename template such as `Receipt_{vendor}_{date}_{amount}` safely.
pub fn render_rule_template(
    template: &str,
    path: &Path,
    decision: &ClassificationDecision,
) -> String {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let orig = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Document");
    let vendor = decision.fields.vendor.as_deref().unwrap_or("Unknown");
    let date = decision.fields.date_iso.as_deref().unwrap_or("Undated");
    let year = date.get(0..4).unwrap_or("0000");
    let month = date.get(5..7).unwrap_or("00");
    let amount = decision
        .fields
        .amount
        .as_ref()
        .map(|a| a.formatted.as_str())
        .unwrap_or("0");

    let mut rendered = template
        .replace("{vendor}", vendor)
        .replace("{date}", date)
        .replace("{year}", year)
        .replace("{month}", month)
        .replace("{amount}", amount)
        .replace("{type}", decision.doc_type.as_str())
        .replace("{orig}", orig)
        .replace("{ext}", ext);

    if !ext.is_empty()
        && !rendered
            .to_ascii_lowercase()
            .ends_with(&format!(".{}", ext.to_ascii_lowercase()))
    {
        rendered = format!("{rendered}.{ext}");
    }

    sanitise_component(&rendered)
}
