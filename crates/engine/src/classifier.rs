use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::traits::{DocType, ExtractedContent};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Currency {
    Inr,
    Usd,
    Eur,
    Gbp,
    Jpy,
}

impl Currency {
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Inr => "₹",
            Self::Usd => "$",
            Self::Eur => "€",
            Self::Gbp => "£",
            Self::Jpy => "¥",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Inr => "INR",
            Self::Usd => "USD",
            Self::Eur => "EUR",
            Self::Gbp => "GBP",
            Self::Jpy => "JPY",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtractedAmount {
    pub currency: Currency,
    pub formatted: String,
    pub raw_match: String,
    pub minor_units: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtractedFields {
    pub vendor: Option<String>,
    pub amount: Option<ExtractedAmount>,
    pub date_iso: Option<String>,
    pub date_raw: Option<String>,
    pub date_ambiguous: bool,
    pub reference: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceSnippet {
    pub signal: String,
    pub field: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RouteDisposition {
    AutoFile,
    NotSure,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassificationDecision {
    pub doc_type: DocType,
    pub language: String,
    pub fields: ExtractedFields,
    pub raw_score: f32,
    pub calibrated_confidence: f32,
    pub disposition: RouteDisposition,
    pub not_sure_reason: Option<String>,
    pub evidence: Vec<EvidenceSnippet>,
}

/// Detects primary document language among `en`, `hi`, `mr`, `es`, `de`, `ja`.
pub fn detect_language(text: &str) -> &'static str {
    let mut devanagari = 0usize;
    let mut japanese = 0usize;
    for ch in text.chars() {
        if ('\u{0900}'..='\u{097F}').contains(&ch) {
            devanagari += 1;
        } else if ('\u{3040}'..='\u{30FF}').contains(&ch) || ('\u{4E00}'..='\u{9FFF}').contains(&ch)
        {
            japanese += 1;
        }
    }
    if japanese >= 3 {
        return "ja";
    }
    if devanagari >= 4 {
        let mr_markers = [
            "देयक",
            "पावती",
            "एकूण",
            "रक्कम",
            "महाराष्ट्र",
            "पुणे",
            "मुंबई",
            "नोंद",
            "करारा",
            "करार",
            "पगार",
            "प्रवास",
            "तारीख",
            "बँक",
            "ग्राहक",
        ];
        if mr_markers.iter().any(|m| text.contains(m)) {
            return "mr";
        }
        return "hi";
    }

    let lower = text.to_lowercase();
    let de_hits = [
        "rechnung",
        "quittung",
        "kontoauszug",
        "steuer",
        "gehaltsabrechnung",
        "vertrag",
        "lebenslauf",
        "gesamtbetrag",
        "mwst",
        "gmbh",
        "datum",
        "buchung",
    ]
    .iter()
    .filter(|w| contains_word(&lower, w))
    .count();

    let es_hits = [
        "factura",
        "recibo",
        "extracto",
        "impuesto",
        "nómina",
        "nomina",
        "contrato",
        "currículum",
        "curriculum",
        "reserva",
        "importe",
        "fecha",
        "iva",
    ]
    .iter()
    .filter(|w| contains_word(&lower, w))
    .count();

    if de_hits >= 2 && de_hits >= es_hits {
        return "de";
    }
    if es_hits >= 2 {
        return "es";
    }
    "en"
}

fn contains_word(haystack_lower: &str, needle_lower: &str) -> bool {
    let mut start = 0usize;
    while let Some(pos) = haystack_lower[start..].find(needle_lower) {
        let abs = start + pos;
        let before_ok = abs == 0
            || !haystack_lower[..abs]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        let end = abs + needle_lower.len();
        let after_ok = end == haystack_lower.len()
            || !haystack_lower[end..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric);
        if before_ok && after_ok {
            return true;
        }
        start = abs + needle_lower.len();
    }
    false
}

fn format_indian_grouping(integer_digits: &str) -> String {
    let clean: String = integer_digits
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    let trimmed = clean.trim_start_matches('0');
    let digits = if trimmed.is_empty() { "0" } else { trimmed };
    let len = digits.len();
    if len <= 3 {
        return digits.to_string();
    }
    let last3 = &digits[len - 3..];
    let rest = &digits[..len - 3];
    let mut rev_groups = Vec::new();
    let mut idx = rest.len();
    while idx > 2 {
        rev_groups.push(&rest[idx - 2..idx]);
        idx -= 2;
    }
    if idx > 0 {
        rev_groups.push(&rest[..idx]);
    }
    rev_groups.reverse();
    format!("{},{}", rev_groups.join(","), last3)
}

fn format_western_grouping(integer_digits: &str) -> String {
    let clean: String = integer_digits
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    let trimmed = clean.trim_start_matches('0');
    let digits = if trimmed.is_empty() { "0" } else { trimmed };
    let mut out = String::new();
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn parse_number_tokens(raw: &str, prefer_eu: bool) -> Option<(i64, String, String)> {
    let s = raw.trim();
    if s.is_empty() || !s.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let last_dot = s.rfind('.');
    let last_comma = s.rfind(',');

    let (int_part, frac_part) = match (last_dot, last_comma) {
        (Some(d), Some(c)) if c > d => {
            // European: 1.234,56
            (&s[..c], Some(&s[c + 1..]))
        }
        (Some(d), Some(c)) if d > c => {
            // US/IN: 1,234.56 or 1,23,456.00
            (&s[..d], Some(&s[d + 1..]))
        }
        (Some(d), None) => {
            let after = &s[d + 1..];
            if after.len() == 3 && prefer_eu {
                (s, None)
            } else if after.len() <= 2 {
                (&s[..d], Some(after))
            } else {
                (s, None)
            }
        }
        (None, Some(c)) => {
            let after = &s[c + 1..];
            if after.len() <= 2 && after.chars().all(|ch| ch.is_ascii_digit()) {
                (&s[..c], Some(after))
            } else {
                (s, None)
            }
        }
        _ => (s, None),
    };

    let int_digits: String = int_part.chars().filter(char::is_ascii_digit).collect();
    if int_digits.is_empty() || int_digits.len() > 11 {
        return None;
    }
    let frac_digits: String = frac_part
        .unwrap_or("00")
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    let frac_2 = match frac_digits.len() {
        0 => "00".to_string(),
        1 => format!("{frac_digits}0"),
        _ => frac_digits[..2].to_string(),
    };

    let whole: i64 = int_digits.parse().ok()?;
    let cents: i64 = frac_2.parse().ok()?;
    let minor = whole.checked_mul(100)?.checked_add(cents)?;
    Some((minor, int_digits, frac_2))
}

fn scan_currency_candidates_in_line(line: &str) -> Vec<(Currency, String, String)> {
    let mut results = Vec::new();
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let (byte_idx, ch) = chars[i];
        let rest = &line[byte_idx..];

        // Prefix currency symbols/codes
        let prefix: Option<(Currency, usize)> = if ch == '₹' {
            Some((Currency::Inr, ch.len_utf8()))
        } else if ch == '$' {
            Some((Currency::Usd, 1))
        } else if ch == '€' {
            Some((Currency::Eur, ch.len_utf8()))
        } else if ch == '£' {
            Some((Currency::Gbp, ch.len_utf8()))
        } else if ch == '¥' || ch == '￥' {
            Some((Currency::Jpy, ch.len_utf8()))
        } else if rest.starts_with("INR ")
            || rest.starts_with("INR\t")
            || rest.starts_with("Rs.")
            || rest.starts_with("Rs ")
        {
            Some((Currency::Inr, 3))
        } else if rest.starts_with("USD ") {
            Some((Currency::Usd, 3))
        } else if rest.starts_with("EUR ") {
            Some((Currency::Eur, 3))
        } else if rest.starts_with("GBP ") {
            Some((Currency::Gbp, 3))
        } else {
            None
        };

        if let Some((cur, skip)) = prefix {
            let after = &line[byte_idx + skip..];
            let trimmed = after.trim_start();
            let ws_len = after.len() - trimmed.len();
            let num_end = trimmed
                .find(|c: char| !(c.is_ascii_digit() || c == ',' || c == '.'))
                .unwrap_or(trimmed.len());
            let num_str = trimmed[..num_end].trim_end_matches(['.', ',']);
            if !num_str.is_empty() && num_str.chars().any(|c| c.is_ascii_digit()) {
                let raw = line[byte_idx..byte_idx + skip + ws_len + num_str.len()].to_string();
                results.push((cur, num_str.to_string(), raw));
                i += 1;
                continue;
            }
        }

        // Suffix currency symbols: e.g. `1.234,56 €`, `1,234.56 EUR`
        if ch.is_ascii_digit() {
            let num_end = rest
                .find(|c: char| !(c.is_ascii_digit() || c == ',' || c == '.'))
                .unwrap_or(rest.len());
            let num_str = rest[..num_end].trim_end_matches(['.', ',']);
            let after = &rest[num_end..];
            let trimmed_after = after.trim_start();
            let ws_len = after.len() - trimmed_after.len();
            let suffix: Option<(Currency, usize)> = if trimmed_after.starts_with('€') {
                Some((Currency::Eur, '€'.len_utf8()))
            } else if trimmed_after.starts_with("EUR") {
                Some((Currency::Eur, 3))
            } else if trimmed_after.starts_with("INR") {
                Some((Currency::Inr, 3))
            } else if trimmed_after.starts_with("USD") {
                Some((Currency::Usd, 3))
            } else if trimmed_after.starts_with("GBP") {
                Some((Currency::Gbp, 3))
            } else if trimmed_after.starts_with('円') {
                Some((Currency::Jpy, '円'.len_utf8()))
            } else {
                None
            };
            if let Some((cur, slen)) = suffix
                && !num_str.is_empty()
            {
                let raw = rest[..num_end + ws_len + slen].to_string();
                results.push((cur, num_str.to_string(), raw));
                // Skip past numeric token
                let adv = byte_idx + num_end;
                while i < chars.len() && chars[i].0 < adv {
                    i += 1;
                }
                continue;
            }
        }

        i += 1;
    }
    results
}

/// Extracts the primary currency-aware total amount from text.
pub fn extract_amount(text: &str) -> Option<ExtractedAmount> {
    let lines: Vec<&str> = text.lines().collect();
    let total_lines = lines.len().max(1);
    let mut best: Option<(i32, ExtractedAmount)> = None;

    for (idx, line) in lines.iter().enumerate() {
        let lower = line.to_lowercase();
        let candidates = scan_currency_candidates_in_line(line);
        if candidates.is_empty() {
            continue;
        }

        let mut line_score = 10i32;
        if [
            "grand total",
            "total due",
            "amount due",
            "total payable",
            "net payable",
            "amount paid",
            "net pay",
            "closing balance",
            "gesamtbetrag",
            "endbetrag",
            "importe total",
            "total a pagar",
            "कुल राशि",
            "कुल देय",
            "एकूण रक्कम",
            "एकूण",
            "合計",
            "ご請求額",
        ]
        .iter()
        .any(|k| lower.contains(k))
        {
            line_score += 60;
        } else if [
            "total",
            "amount",
            "betrag",
            "summe",
            "importe",
            "राशि",
            "रक्कम",
        ]
        .iter()
        .any(|k| lower.contains(k))
            && !lower.contains("subtotal")
            && !lower.contains("sub-total")
        {
            line_score += 35;
        }

        if [
            "subtotal",
            "sub-total",
            "cgst",
            "sgst",
            "igst",
            "gst",
            "vat",
            "mwst",
            "iva",
            "tax",
            "discount",
            "opening balance",
            "小計",
            "消費税",
        ]
        .iter()
        .any(|k| lower.contains(k))
            && !lower.contains("grand total")
            && !lower.contains("total payable")
            && !lower.contains("total due")
            && !lower.contains("inkl")
        {
            line_score -= 60;
        }

        if idx * 2 >= total_lines {
            line_score += 8;
        }

        for (cur, num_str, raw_match) in candidates {
            let prefer_eu = cur == Currency::Eur;
            let Some((minor_units, int_digits, frac_2)) = parse_number_tokens(&num_str, prefer_eu)
            else {
                continue;
            };
            if minor_units <= 0 {
                continue;
            }

            let formatted = match cur {
                Currency::Inr => format!("₹{}.{}", format_indian_grouping(&int_digits), frac_2),
                Currency::Usd => format!("${}.{}", format_western_grouping(&int_digits), frac_2),
                Currency::Eur => format!("€{}.{}", format_western_grouping(&int_digits), frac_2),
                Currency::Gbp => format!("£{}.{}", format_western_grouping(&int_digits), frac_2),
                Currency::Jpy => format!("¥{}", format_western_grouping(&int_digits)),
            };

            let candidate = ExtractedAmount {
                currency: cur,
                formatted,
                raw_match,
                minor_units,
            };

            match &best {
                Some((best_score, best_amt))
                    if *best_score > line_score
                        || (*best_score == line_score
                            && best_amt.minor_units >= candidate.minor_units) => {}
                _ => best = Some((line_score, candidate)),
            }
        }
    }

    best.filter(|(score, _)| *score > 0).map(|(_, amt)| amt)
}

fn month_name_to_num(token: &str) -> Option<u32> {
    match token.trim_matches(['.', ',', ' ']).to_lowercase().as_str() {
        "jan" | "january" | "ene" | "enero" | "jän" | "januar" => Some(1),
        "feb" | "february" | "febrero" | "februar" => Some(2),
        "mar" | "march" | "marzo" | "mär" | "märz" | "maerz" => Some(3),
        "apr" | "april" | "abr" | "abril" => Some(4),
        "may" | "mayo" | "mai" => Some(5),
        "jun" | "june" | "junio" | "juni" => Some(6),
        "jul" | "july" | "julio" | "juli" => Some(7),
        "aug" | "august" | "ago" | "agosto" => Some(8),
        "sep" | "sept" | "september" | "septiembre" => Some(9),
        "oct" | "october" | "octubre" | "okt" | "oktober" => Some(10),
        "nov" | "november" | "noviembre" => Some(11),
        "dec" | "december" | "dic" | "diciembre" | "dez" | "dezember" => Some(12),
        _ => None,
    }
}

fn valid_ymd(y: u32, m: u32, d: u32) -> bool {
    if !(1990..=2099).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return false;
    }
    let max_d = match m {
        2 => {
            if (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400) {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    d <= max_d
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateOrderHint {
    Dmy,
    Mdy,
    Unknown,
}

pub fn infer_date_order_hint(
    text: &str,
    language: &str,
    currency: Option<Currency>,
) -> DateOrderHint {
    let lower = text.to_lowercase();
    if lower.contains("dd/mm") || lower.contains("dd-mm") || lower.contains("dd.mm") {
        return DateOrderHint::Dmy;
    }
    if lower.contains("mm/dd") || lower.contains("mm-dd") {
        return DateOrderHint::Mdy;
    }
    if matches!(language, "hi" | "mr" | "es" | "de") {
        return DateOrderHint::Dmy;
    }
    if matches!(
        currency,
        Some(Currency::Inr) | Some(Currency::Eur) | Some(Currency::Gbp)
    ) {
        return DateOrderHint::Dmy;
    }
    if [
        "gstin",
        "pan ",
        "vat",
        "mwst",
        "nif",
        "cif",
        "uk ",
        "india",
        "mumbai",
        "pune",
        "bengaluru",
        "delhi",
        "berlin",
        "madrid",
        "london",
    ]
    .iter()
    .any(|m| lower.contains(m))
    {
        return DateOrderHint::Dmy;
    }
    if currency == Some(Currency::Usd)
        && [
            "ein",
            "ssn",
            "irs",
            "w-2",
            "1099",
            "california",
            "texas",
            "new york",
            "seattle",
            "usa",
            "united states",
        ]
        .iter()
        .any(|m| lower.contains(m))
    {
        return DateOrderHint::Mdy;
    }
    DateOrderHint::Unknown
}

#[derive(Debug, Clone)]
pub struct ExtractedDate {
    pub iso: Option<String>,
    pub raw: Option<String>,
    pub ambiguous: bool,
}

/// Extracts and resolves a document date using unambiguous formats or explicit locale/currency context.
pub fn extract_date(text: &str, language: &str, currency: Option<Currency>) -> ExtractedDate {
    let order_hint = infer_date_order_hint(text, language, currency);
    let mut best: Option<(i32, ExtractedDate)> = None;

    for (idx, line) in text.lines().enumerate() {
        let lower = line.to_lowercase();
        let mut line_bonus = if [
            "invoice date",
            "bill date",
            "receipt date",
            "statement date",
            "issued",
            "date:",
            "dated",
            "fecha",
            "rechnungsdatum",
            "datum",
            "दिनांक",
            "तारीख",
            "発行日",
            "日付",
        ]
        .iter()
        .any(|k| lower.contains(k))
        {
            40
        } else if [
            "due date",
            "valid until",
            "expiry",
            "fälligkeitsdatum",
            "vencimiento",
        ]
        .iter()
        .any(|k| lower.contains(k))
        {
            -20
        } else {
            10
        };
        if idx < 12 {
            line_bonus += 5;
        }

        // 1) Japanese: YYYY年M月D日
        for tok in line.split_whitespace() {
            if let Some((y_part, rest)) = tok.split_once('年')
                && let Some((m_part, d_rest)) = rest.split_once('月')
                && let Some((d_part, _)) = d_rest.split_once('日')
            {
                let y_str: String = y_part.chars().filter(char::is_ascii_digit).collect();
                let m_str: String = m_part.chars().filter(char::is_ascii_digit).collect();
                let d_str: String = d_part.chars().filter(char::is_ascii_digit).collect();
                if let (Ok(y), Ok(m), Ok(d)) = (
                    y_str.parse::<u32>(),
                    m_str.parse::<u32>(),
                    d_str.parse::<u32>(),
                ) && valid_ymd(y, m, d)
                {
                    let iso = format!("{y:04}-{m:02}-{d:02}");
                    let raw = format!("{y_str}年{m_str}月{d_str}日");
                    let cand = ExtractedDate {
                        iso: Some(iso),
                        raw: Some(raw),
                        ambiguous: false,
                    };
                    if best.as_ref().is_none_or(|(s, _)| line_bonus + 20 > *s) {
                        best = Some((line_bonus + 20, cand));
                    }
                }
            }
        }

        // 2) ISO YYYY-MM-DD or YYYY/MM/DD
        for token in line.split(|c: char| !(c.is_ascii_digit() || c == '-' || c == '/' || c == '.'))
        {
            let t = token.trim_matches(['.', '-', '/']);
            let sep = if t.contains('-') {
                '-'
            } else if t.contains('/') {
                '/'
            } else if t.contains('.') {
                '.'
            } else {
                continue;
            };
            let parts: Vec<&str> = t.split(sep).collect();
            if parts.len() != 3 {
                continue;
            }
            if parts[0].len() == 4
                && let (Ok(y), Ok(m), Ok(d)) = (
                    parts[0].parse::<u32>(),
                    parts[1].parse::<u32>(),
                    parts[2].parse::<u32>(),
                )
                && valid_ymd(y, m, d)
            {
                let iso = format!("{y:04}-{m:02}-{d:02}");
                let cand = ExtractedDate {
                    iso: Some(iso),
                    raw: Some(t.to_string()),
                    ambiguous: false,
                };
                if best.as_ref().is_none_or(|(s, _)| line_bonus + 20 > *s) {
                    best = Some((line_bonus + 20, cand));
                }
            } else if parts[2].len() == 4
                && let (Ok(a), Ok(b), Ok(y)) = (
                    parts[0].parse::<u32>(),
                    parts[1].parse::<u32>(),
                    parts[2].parse::<u32>(),
                )
            {
                let resolved = if a > 12 && valid_ymd(y, b, a) {
                    Some((y, b, a, false))
                } else if b > 12 && valid_ymd(y, a, b) {
                    Some((y, a, b, false))
                } else if a <= 12 && b <= 12 {
                    match order_hint {
                        DateOrderHint::Dmy if valid_ymd(y, b, a) => Some((y, b, a, false)),
                        DateOrderHint::Mdy if valid_ymd(y, a, b) => Some((y, a, b, false)),
                        _ => Some((y, b, a, true)),
                    }
                } else {
                    None
                };

                if let Some((yr, mo, dy, ambiguous)) = resolved {
                    let cand = if ambiguous {
                        ExtractedDate {
                            iso: None,
                            raw: Some(t.to_string()),
                            ambiguous: true,
                        }
                    } else {
                        ExtractedDate {
                            iso: Some(format!("{yr:04}-{mo:02}-{dy:02}")),
                            raw: Some(t.to_string()),
                            ambiguous: false,
                        }
                    };
                    let score = line_bonus + if ambiguous { 5 } else { 15 };
                    if best.as_ref().is_none_or(|(s, _)| score > *s) {
                        best = Some((score, cand));
                    }
                }
            }
        }

        // 3) Named month formats: `09 Nov 2026`, `Nov 09, 2026`, `9 de noviembre de 2026`
        let words: Vec<&str> = line
            .split_whitespace()
            .filter(|w| !w.eq_ignore_ascii_case("de"))
            .collect();
        for win in words.windows(3) {
            if let Some(m) = month_name_to_num(win[1])
                && let (Ok(d), Ok(y)) = (
                    win[0].trim_matches(['.', ',']).parse::<u32>(),
                    win[2].trim_matches(['.', ',']).parse::<u32>(),
                )
                && valid_ymd(y, m, d)
            {
                let iso = format!("{y:04}-{m:02}-{d:02}");
                let raw = format!("{} {} {}", win[0], win[1], win[2]);
                let cand = ExtractedDate {
                    iso: Some(iso),
                    raw: Some(raw),
                    ambiguous: false,
                };
                if best.as_ref().is_none_or(|(s, _)| line_bonus + 18 > *s) {
                    best = Some((line_bonus + 18, cand));
                }
            } else if let Some(m) = month_name_to_num(win[0])
                && let (Ok(d), Ok(y)) = (
                    win[1].trim_matches(['.', ',']).parse::<u32>(),
                    win[2].trim_matches(['.', ',']).parse::<u32>(),
                )
                && valid_ymd(y, m, d)
            {
                let iso = format!("{y:04}-{m:02}-{d:02}");
                let raw = format!("{} {} {}", win[0], win[1], win[2]);
                let cand = ExtractedDate {
                    iso: Some(iso),
                    raw: Some(raw),
                    ambiguous: false,
                };
                if best.as_ref().is_none_or(|(s, _)| line_bonus + 18 > *s) {
                    best = Some((line_bonus + 18, cand));
                }
            }
        }
    }

    best.map(|(_, d)| d).unwrap_or(ExtractedDate {
        iso: None,
        raw: None,
        ambiguous: false,
    })
}

fn clean_vendor_candidate(raw: &str) -> Option<String> {
    let cleaned = raw
        .trim()
        .trim_matches(|c: char| matches!(c, ':' | '-' | '|' | ',' | '.'))
        .trim();
    if cleaned.chars().count() < 2 || cleaned.chars().count() > 64 {
        return None;
    }
    if cleaned
        .chars()
        .all(|c| c.is_ascii_digit() || c.is_whitespace())
    {
        return None;
    }
    let lower = cleaned.to_lowercase();
    if [
        "invoice",
        "tax invoice",
        "receipt",
        "bank statement",
        "statement",
        "payslip",
        "boarding pass",
        "total",
        "date",
        "amount",
        "bill to",
        "ship to",
        "rechnung",
        "factura",
        "領収書",
        "請求書",
    ]
    .contains(&lower.as_str())
    {
        return None;
    }
    Some(cleaned.to_string())
}

/// Extracts issuer / vendor / institution name from labelled fields or document headers.
pub fn extract_vendor(text: &str) -> Option<String> {
    const LABELS: &[&str] = &[
        "vendor:",
        "merchant:",
        "billed by:",
        "bill from:",
        "sold by:",
        "seller:",
        "issuer:",
        "from:",
        "company:",
        "employer:",
        "bank:",
        "airline:",
        "carrier:",
        "hotel:",
        "provider:",
        "विक्रेता:",
        "दुकान:",
        "कंपनी:",
        "बैंक:",
        "emisor:",
        "proveedor:",
        "empresa:",
        "banco:",
        "aussteller:",
        "firma:",
        "händler:",
        "発行元:",
        "店舗:",
        "会社名:",
    ];

    for line in text.lines().take(30) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_lowercase();
        for label in LABELS {
            if let Some(pos) = lower.find(label) {
                let after = &trimmed[pos + label.len()..];
                // Take segment up to double space, tab, or another label separator
                let seg = after.split("  ").next().unwrap_or(after);
                if let Some(v) = clean_vendor_candidate(seg) {
                    return Some(v);
                }
            }
        }
    }

    const ORG_MARKERS: &[&str] = &[
        "pvt ltd",
        "private limited",
        "ltd",
        "llp",
        "inc",
        "corp",
        "llc",
        "gmbh",
        "ag",
        "s.l.",
        "s.a.",
        "bank",
        "airlines",
        "airways",
        "railways",
        "telecom",
        "electric",
        "solutions",
        "systems",
        "technologies",
        "services",
        "cloud",
        "mart",
        "stores",
        "pharmacy",
        "株式会社",
        "銀行",
    ];
    for line in text.lines().take(8) {
        let trimmed = line.trim();
        let lower = trimmed.to_lowercase();
        if ORG_MARKERS.iter().any(|m| lower.contains(m))
            && let Some(v) = clean_vendor_candidate(trimmed)
        {
            return Some(v);
        }
    }

    None
}

/// Extracts document reference / invoice / booking number.
pub fn extract_reference(text: &str) -> Option<String> {
    const REF_LABELS: &[&str] = &[
        "invoice no:",
        "invoice #:",
        "invoice #",
        "inv no:",
        "receipt #:",
        "receipt no:",
        "order #:",
        "booking ref:",
        "pnr:",
        "reference:",
        "ref:",
        "rechnungsnr.:",
        "rechnungsnummer:",
        "nº factura:",
        "factura:",
        "बिल नं:",
        "रसीद नं:",
        "請求番号:",
    ];
    for line in text.lines().take(25) {
        let lower = line.to_lowercase();
        for label in REF_LABELS {
            if let Some(pos) = lower.find(label) {
                let tail = line[pos + label.len()..].trim();
                let tok = tail.split_whitespace().next().unwrap_or("");
                let clean =
                    tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '/');
                if clean.len() >= 3
                    && clean.len() <= 32
                    && clean.chars().any(|c| c.is_ascii_digit())
                {
                    return Some(clean.to_string());
                }
            }
        }
    }
    None
}

/// Hallucination guard: checks that extracted fields actually appear in `source_text` after normalisation.
pub fn verify_fields_grounded(fields: &mut ExtractedFields, source_text: &str) {
    let norm_src: String = source_text
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    if let Some(vendor) = &fields.vendor {
        let norm_v = vendor
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if !norm_src.contains(&norm_v) {
            fields.vendor = None;
        }
    }

    if let Some(amt) = &fields.amount {
        let norm_raw = amt
            .raw_match
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if !norm_src.contains(&norm_raw) {
            fields.amount = None;
        }
    }

    if let Some(raw_date) = &fields.date_raw {
        let norm_d = raw_date
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if !norm_src.contains(&norm_d) {
            fields.date_iso = None;
            fields.date_raw = None;
        }
    } else {
        fields.date_iso = None;
    }

    if let Some(r) = &fields.reference
        && !norm_src.contains(&r.to_lowercase())
    {
        fields.reference = None;
    }
}

fn score_doc_types(
    path: &Path,
    content: &ExtractedContent,
    text_lower: &str,
) -> Vec<(DocType, f32)> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let mut scores = [
        (DocType::Invoice, 0.0f32),
        (DocType::Receipt, 0.0),
        (DocType::BankStatement, 0.0),
        (DocType::Tax, 0.0),
        (DocType::Payslip, 0.0),
        (DocType::Id, 0.0),
        (DocType::Ticket, 0.0),
        (DocType::Booking, 0.0),
        (DocType::Contract, 0.0),
        (DocType::Resume, 0.0),
        (DocType::Paper, 0.0),
        (DocType::Notes, 0.0),
        (DocType::Screenshot, 0.0),
        (DocType::Photo, 0.0),
        (DocType::Recording, 0.0),
        (DocType::Installer, 0.0),
        (DocType::Archive, 0.0),
        (DocType::Code, 0.0),
        (DocType::Other, 0.15),
    ];

    let mut add = |dt: DocType, delta: f32| {
        if let Some(entry) = scores.iter_mut().find(|(t, _)| *t == dt) {
            entry.1 += delta;
        }
    };

    // Container / extension priors
    match ext.as_str() {
        "exe" | "msi" | "msix" | "appx" => add(DocType::Installer, 1.0),
        "zip" | "7z" | "rar" | "tar" | "gz" => add(DocType::Archive, 1.0),
        "rs" | "ts" | "tsx" | "js" | "py" | "go" | "java" | "cs" | "cpp" | "h" => {
            add(DocType::Code, 0.95)
        }
        "wav" | "mp3" | "m4a" | "ogg" | "opus" | "amr" => add(DocType::Recording, 0.95),
        _ => {}
    }

    let count_terms =
        |terms: &[&str]| -> usize { terms.iter().filter(|t| text_lower.contains(**t)).count() };

    let invoice_hits = count_terms(&[
        "tax invoice",
        "invoice",
        "bill to",
        "due date",
        "gstin",
        "rechnung",
        "rechnungsnr",
        "factura",
        "nº factura",
        "चालान",
        "बीजक",
        "देयक",
        "請求書",
        "ご請求",
    ]);
    if invoice_hits > 0 {
        add(DocType::Invoice, 0.45 + 0.16 * invoice_hits as f32);
    }

    let receipt_hits = count_terms(&[
        "receipt",
        "payment receipt",
        "pos ",
        "cashier",
        "thank you for shopping",
        "quittung",
        "kassenbon",
        "recibo",
        "ticket de compra",
        "रसीद",
        "पावती",
        "領収書",
        "レシート",
    ]);
    if receipt_hits > 0 {
        add(DocType::Receipt, 0.48 + 0.16 * receipt_hits as f32);
    }

    let statement_hits = count_terms(&[
        "bank statement",
        "account statement",
        "opening balance",
        "closing balance",
        "ifsc",
        "iban",
        "kontoauszug",
        "extracto bancario",
        "खाता विवरण",
        "बँक विवरण",
        "取引明細",
        "口座残高",
    ]);
    if statement_hits > 0 {
        add(DocType::BankStatement, 0.48 + 0.17 * statement_hits as f32);
    }

    let tax_hits = count_terms(&[
        "income tax",
        "form 16",
        "1099",
        "w-2",
        "itr-",
        "assessment year",
        "tax return",
        "steuerbescheid",
        "finanzamt",
        "declaración de la renta",
        "irpf",
        "आयकर",
        "कर विवरण",
        "確定申告",
        "源泉徴収",
    ]);
    if tax_hits > 0 {
        add(DocType::Tax, 0.50 + 0.18 * tax_hits as f32);
    }

    let payslip_hits = count_terms(&[
        "payslip",
        "pay stub",
        "salary slip",
        "earnings",
        "deductions",
        "net pay",
        "basic salary",
        "gehaltsabrechnung",
        "entgeltabrechnung",
        "nómina",
        "nomina",
        "salario neto",
        "वेतन पर्ची",
        "पगार पत्रक",
        "給与明細",
    ]);
    if payslip_hits > 0 {
        add(DocType::Payslip, 0.50 + 0.18 * payslip_hits as f32);
    }

    let id_hits = count_terms(&[
        "passport",
        "driver license",
        "driving licence",
        "national id",
        "aadhaar",
        "pan card",
        "personalausweis",
        "dni",
        "पहचान पत्र",
        "ओळखपत्र",
        "運転免許証",
        "パスポート",
    ]);
    if id_hits > 0 {
        add(DocType::Id, 0.52 + 0.18 * id_hits as f32);
    }

    let ticket_hits = count_terms(&[
        "boarding pass",
        "e-ticket",
        "pnr",
        "seat ",
        "gate ",
        "departure",
        "flight ",
        "rail",
        "bordkarte",
        "tarjeta de embarque",
        "बोर्डिंग पास",
        "तिकीट",
        "搭乗券",
        "乗車券",
    ]);
    if ticket_hits > 0 {
        add(DocType::Ticket, 0.48 + 0.17 * ticket_hits as f32);
    }

    let booking_hits = count_terms(&[
        "booking confirmation",
        "reservation",
        "check-in",
        "check-out",
        "itinerary",
        "hotel",
        "buchungsbestätigung",
        "reservierung",
        "reserva",
        "बुकिंग",
        "आरक्षण",
        "予約確認",
    ]);
    if booking_hits > 0 {
        add(DocType::Booking, 0.48 + 0.16 * booking_hits as f32);
    }

    let contract_hits = count_terms(&[
        "agreement",
        "contract",
        "terms and conditions",
        "whereas",
        "governing law",
        "signature",
        "vertrag",
        "vereinbarung",
        "contrato",
        "acuerdo",
        "अनुबंध",
        "करार",
        "契約書",
    ]);
    if contract_hits > 0 {
        add(DocType::Contract, 0.46 + 0.16 * contract_hits as f32);
    }

    let resume_hits = count_terms(&[
        "curriculum vitae",
        "resume",
        "work experience",
        "education",
        "skills",
        "lebenslauf",
        "berufserfahrung",
        "currículum",
        "experiencia laboral",
        "बायोडाटा",
        "कार्य अनुभव",
        "履歴書",
        "職務経歴書",
    ]);
    if resume_hits > 0 {
        add(DocType::Resume, 0.48 + 0.16 * resume_hits as f32);
    }

    let paper_hits = count_terms(&[
        "abstract",
        "introduction",
        "methodology",
        "references",
        "doi:",
        "arxiv:",
        "et al.",
        "zusammenfassung",
        "resumen",
        "शोध पत्र",
        "सारांश",
        "要旨",
        "参考文献",
    ]);
    if paper_hits > 0 {
        add(DocType::Paper, 0.45 + 0.15 * paper_hits as f32);
    }

    let notes_hits = count_terms(&[
        "lecture notes",
        "meeting notes",
        "study notes",
        "agenda",
        "action items",
        "vorlesungsnotizen",
        "apuntes",
        "व्याख्यान नोट्स",
        "टिप्पण्या",
        "講義ノート",
        "メモ",
    ]);
    if notes_hits > 0 {
        add(DocType::Notes, 0.46 + 0.16 * notes_hits as f32);
    }

    // Image & screenshot heuristics
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp") {
        let screen_match = content
            .metadata
            .get("screen_resolution_match")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let ui_hits = count_terms(&[
            "file",
            "edit",
            "view",
            "settings",
            "localhost",
            "error",
            "warning",
            "terminal",
            "dashboard",
            "screenshot",
            "chrome",
            "powershell",
        ]);
        if screen_match && ui_hits >= 1 {
            add(DocType::Screenshot, 0.88);
        } else if ui_hits >= 3 {
            add(DocType::Screenshot, 0.72);
        } else if invoice_hits == 0
            && receipt_hits == 0
            && ticket_hits == 0
            && notes_hits == 0
            && !text_lower.chars().any(|c| c.is_ascii_digit())
            && text_lower.split_whitespace().count() <= 2
        {
            add(DocType::Photo, 0.76);
        }
    }

    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
    scores.to_vec()
}

/// Calibrates raw rule strength + margin + extraction quality into [0.0, 0.99] probability.
fn calibrate_confidence(
    top_score: f32,
    margin: f32,
    doc_type: DocType,
    fields: &ExtractedFields,
    content: &ExtractedContent,
) -> f32 {
    if doc_type == DocType::Other {
        return 0.35;
    }

    let mut logit = -0.6 + (top_score * 2.2) + (margin * 1.4);

    if matches!(
        doc_type,
        DocType::Invoice
            | DocType::Receipt
            | DocType::BankStatement
            | DocType::Payslip
            | DocType::Tax
    ) {
        if fields.amount.is_some() {
            logit += 0.45;
        } else {
            logit -= 2.4;
        }
        if fields.vendor.is_some() {
            logit += 0.35;
        }
        if fields.date_iso.is_some() {
            logit += 0.30;
        } else {
            logit -= 0.9;
        }
    }

    if fields.date_ambiguous {
        logit -= 1.3;
    }

    if content.needs_ocr {
        let ocr_conf = content
            .metadata
            .get("ocr_confidence")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as f32;
        if ocr_conf < 0.45 && doc_type != DocType::Photo {
            logit -= 1.4;
        } else {
            logit += (ocr_conf - 0.5) * 0.6;
        }
    }

    let prob = 1.0 / (1.0 + (-logit).exp());
    prob.clamp(0.05, 0.99)
}

pub const M1_AUTO_FILE_THRESHOLD: f32 = 0.88;

/// Runs deterministic M1 classification, field extraction, grounding check, and calibration.
pub fn classify_document(path: &Path, content: &ExtractedContent) -> ClassificationDecision {
    let text = &content.text;
    let language = content
        .language_hint
        .as_deref()
        .map(|tag| tag.split('-').next().unwrap_or("en").to_string())
        .unwrap_or_else(|| detect_language(text).to_string());

    let amount = extract_amount(text);
    let date = extract_date(text, &language, amount.as_ref().map(|a| a.currency));
    let vendor = extract_vendor(text);
    let reference = extract_reference(text);

    let mut fields = ExtractedFields {
        vendor,
        amount,
        date_iso: date.iso,
        date_raw: date.raw,
        date_ambiguous: date.ambiguous,
        reference,
    };
    verify_fields_grounded(&mut fields, text);

    let text_lower = text.to_lowercase();
    let ranked = score_doc_types(path, content, &text_lower);
    let (doc_type, top_score) = ranked[0];
    let second_score = ranked.get(1).map(|x| x.1).unwrap_or(0.0);
    let margin = (top_score - second_score).max(0.0);

    let calibrated = calibrate_confidence(top_score, margin, doc_type, &fields, content);

    let mut not_sure_reason = None;
    let non_ws_chars = text.chars().filter(|c| !c.is_whitespace()).count();
    let pending_whisper = content
        .metadata
        .get("pending_whisper")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let requires_amount = matches!(
        doc_type,
        DocType::Invoice
            | DocType::Receipt
            | DocType::BankStatement
            | DocType::Payslip
            | DocType::Tax
    );
    let requires_date = matches!(
        doc_type,
        DocType::Invoice | DocType::BankStatement | DocType::Payslip | DocType::Booking
    );

    let disposition = if pending_whisper {
        not_sure_reason = Some("Audio transcription awaits Whisper (M4)".to_string());
        RouteDisposition::NotSure
    } else if fields.date_ambiguous {
        not_sure_reason = Some("Ambiguous DD/MM vs MM/DD date without locale context".to_string());
        RouteDisposition::NotSure
    } else if doc_type == DocType::Other {
        not_sure_reason = Some("No document rules matched confidently".to_string());
        RouteDisposition::NotSure
    } else if content.needs_ocr && doc_type != DocType::Photo && non_ws_chars < 15 {
        not_sure_reason = Some(
            "OCR yielded insufficient text (missing language pack or heavy degradation)"
                .to_string(),
        );
        RouteDisposition::NotSure
    } else if requires_amount && fields.amount.is_none() {
        not_sure_reason =
            Some("No verified currency amount found in financial document".to_string());
        RouteDisposition::NotSure
    } else if requires_date && fields.date_iso.is_none() {
        not_sure_reason =
            Some("No verified date found in dated financial/booking document".to_string());
        RouteDisposition::NotSure
    } else if calibrated >= M1_AUTO_FILE_THRESHOLD {
        RouteDisposition::AutoFile
    } else {
        not_sure_reason = Some(format!(
            "Calibrated confidence {:.2} below auto-file threshold {:.2}",
            calibrated, M1_AUTO_FILE_THRESHOLD
        ));
        RouteDisposition::NotSure
    };

    let mut evidence = Vec::new();
    if let Some(v) = &fields.vendor {
        evidence.push(EvidenceSnippet {
            signal: "rules".to_string(),
            field: "vendor".to_string(),
            snippet: v.clone(),
        });
    }
    if let Some(a) = &fields.amount {
        evidence.push(EvidenceSnippet {
            signal: "rules".to_string(),
            field: "amount".to_string(),
            snippet: format!("{} (from '{}')", a.formatted, a.raw_match),
        });
    }
    if let Some(d) = &fields.date_iso {
        evidence.push(EvidenceSnippet {
            signal: "rules".to_string(),
            field: "date".to_string(),
            snippet: d.clone(),
        });
    }

    ClassificationDecision {
        doc_type,
        language,
        fields,
        raw_score: top_score,
        calibrated_confidence: calibrated,
        disposition,
        not_sure_reason,
        evidence,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_indian_currency_and_prefers_grand_total() {
        let text = "\
Tax Invoice
Vendor: Apex Cloud Solutions Pvt Ltd
Invoice Date: 09/11/2026
Subtotal: ₹1,04,623.73
CGST 9%: ₹9,416.13
SGST 9%: ₹9,416.14
Grand Total: ₹1,23,456.00
";
        let amt = extract_amount(text).expect("amount");
        assert_eq!(amt.currency, Currency::Inr);
        assert_eq!(amt.formatted, "₹1,23,456.00");
        assert_eq!(amt.minor_units, 12_345_600);

        let date = extract_date(text, "en", Some(amt.currency));
        assert!(!date.ambiguous);
        assert_eq!(date.iso.as_deref(), Some("2026-11-09"));
    }

    #[test]
    fn refuses_to_guess_ambiguous_date_without_context() {
        let text = "Receipt\nDate: 04/05/2026\nTotal: 42.00";
        let date = extract_date(text, "en", None);
        assert!(date.ambiguous);
        assert!(date.iso.is_none());
    }

    #[test]
    fn extracts_european_dot_thousands_comma_decimal() {
        let text = "Rechnung\nFirma: Nordwind GmbH\nDatum: 19.10.2026\nGesamtbetrag: 1.234,56 €";
        let amt = extract_amount(text).expect("eur amount");
        assert_eq!(amt.currency, Currency::Eur);
        assert_eq!(amt.formatted, "€1,234.56");
        assert_eq!(amt.minor_units, 123_456);
    }

    #[test]
    fn hallucination_guard_strips_ungrounded_fields() {
        let mut fields = ExtractedFields {
            vendor: Some("Invented Corp".to_string()),
            amount: Some(ExtractedAmount {
                currency: Currency::Usd,
                formatted: "$99.00".to_string(),
                raw_match: "$99.00".to_string(),
                minor_units: 9900,
            }),
            date_iso: Some("2026-01-01".to_string()),
            date_raw: Some("2026-01-01".to_string()),
            date_ambiguous: false,
            reference: Some("INV-999".to_string()),
        };
        verify_fields_grounded(&mut fields, "Real Corp Invoice 2026-01-01");
        assert!(fields.vendor.is_none());
        assert!(fields.amount.is_none());
        assert_eq!(fields.date_iso.as_deref(), Some("2026-01-01"));
        assert!(fields.reference.is_none());
    }
}
