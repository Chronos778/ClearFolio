use std::fs::File;
use std::io::Read;
use std::path::Path;

use quick_xml::Reader;
use quick_xml::escape::unescape;
use quick_xml::events::Event;
use serde_json::json;
use zip::ZipArchive;

use crate::error::{EngineError, EngineResult};
use crate::traits::{ExtractedContent, Extractor};

const MAX_XML_BYTES: usize = 2 * 1024 * 1024;
const MAX_TEXT_CHARS: usize = 64_000;

fn read_zip_entry_limited(
    archive: &mut ZipArchive<File>,
    name: &str,
) -> EngineResult<Option<String>> {
    let Ok(mut entry) = archive.by_name(name) else {
        return Ok(None);
    };
    let mut buf = Vec::new();
    let mut limited = (&mut entry).take(MAX_XML_BYTES as u64);
    limited.read_to_end(&mut buf).map_err(|e| EngineError::Io {
        context: format!("reading OOXML entry {name}"),
        source: e,
    })?;
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

fn extract_xml_text_tags(xml: &str, text_tags: &[&str], break_tags: &[&str]) -> String {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut out = String::new();
    let mut in_text_tag = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let local = e.local_name();
                let name = local.as_ref();
                if text_tags.contains(&name) {
                    in_text_tag = true;
                } else if break_tags.contains(&name) && !out.ends_with('\n') && !out.is_empty() {
                    out.push('\n');
                }
            }
            Ok(Event::End(e)) => {
                let local = e.local_name();
                let name = local.as_ref();
                if text_tags.contains(&name) {
                    in_text_tag = false;
                    if !out.ends_with(' ') && !out.ends_with('\n') {
                        out.push(' ');
                    }
                } else if break_tags.contains(&name) && !out.ends_with('\n') && !out.is_empty() {
                    out.push('\n');
                }
            }
            Ok(Event::Text(t)) if in_text_tag => {
                if let Ok(decoded) = unescape(t.as_ref()) {
                    out.push_str(&decoded);
                } else {
                    out.push_str(t.as_ref());
                }
                if out.len() >= MAX_TEXT_CHARS {
                    break;
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }

    out.trim().to_string()
}

fn extract_shared_strings(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut strings = Vec::new();
    let mut cur = String::new();
    let mut in_si = false;
    let mut in_t = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                "si" => {
                    in_si = true;
                    cur.clear();
                }
                "t" if in_si => in_t = true,
                _ => {}
            },
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                "t" => in_t = false,
                "si" => {
                    in_si = false;
                    strings.push(cur.clone());
                }
                _ => {}
            },
            Ok(Event::Text(t)) if in_si && in_t => {
                if let Ok(decoded) = unescape(t.as_ref()) {
                    cur.push_str(&decoded);
                } else {
                    cur.push_str(t.as_ref());
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
    strings
}

fn extract_xlsx_sheet(xml: &str, shared: &[String]) -> String {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut out = String::new();
    let mut cell_is_shared = false;
    let mut in_value = false;
    let mut in_inline_t = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                "c" => {
                    cell_is_shared = e
                        .attributes()
                        .flatten()
                        .any(|a| a.key.as_ref() == "t" && a.value.as_ref() == "s");
                }
                "v" => in_value = true,
                "t" => in_inline_t = true,
                "row" if !out.is_empty() && !out.ends_with('\n') => out.push('\n'),
                _ => {}
            },
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                "v" => in_value = false,
                "t" => in_inline_t = false,
                "row" if !out.is_empty() && !out.ends_with('\n') => out.push('\n'),
                _ => {}
            },
            Ok(Event::Text(t)) if in_value || in_inline_t => {
                let raw =
                    unescape(t.as_ref()).unwrap_or_else(|_| std::borrow::Cow::Borrowed(t.as_ref()));
                let text_val = if in_value && cell_is_shared {
                    raw.trim()
                        .parse::<usize>()
                        .ok()
                        .and_then(|idx| shared.get(idx))
                        .map(String::as_str)
                        .unwrap_or("")
                } else {
                    raw.as_ref()
                };
                if !text_val.is_empty() {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\t');
                    }
                    out.push_str(text_val);
                }
                if out.len() >= MAX_TEXT_CHARS {
                    break;
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
    out.trim().to_string()
}

/// Extracts text from OOXML documents (`.docx`, `.xlsx`, `.pptx`) and records metadata-only for legacy `.doc`/`.xls`/`.ppt`.
#[derive(Debug, Default, Clone, Copy)]
pub struct OfficeExtractor;

impl Extractor for OfficeExtractor {
    fn supports_extension(&self, ext: &str) -> bool {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "docx" | "xlsx" | "pptx" | "doc" | "xls" | "ppt"
        )
    }

    fn extract(&self, path: &Path) -> EngineResult<ExtractedContent> {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        if matches!(ext.as_str(), "doc" | "xls" | "ppt") {
            let file_name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            return Ok(ExtractedContent {
                text: file_name,
                language_hint: None,
                page_count: 1,
                needs_ocr: false,
                metadata: json!({ "source": "legacy_office_metadata_only", "ext": ext }),
            });
        }

        let file = File::open(path).map_err(|e| EngineError::Io {
            context: format!("opening Office document {}", path.display()),
            source: e,
        })?;
        let mut archive = ZipArchive::new(file).map_err(|e| {
            EngineError::actionable(
                "E_OFFICE_ZIP",
                format!("Could not read Office container '{}'.", path.display()),
                e.to_string(),
                "Ensure the file is an unencrypted .docx, .xlsx, or .pptx archive.",
            )
        })?;

        let mut parts = Vec::new();
        match ext.as_str() {
            "docx" => {
                let mut names: Vec<String> = (0..archive.len())
                    .filter_map(|i| {
                        archive
                            .by_index(i)
                            .ok()
                            .and_then(|f| f.name().ok().map(|n| n.into_owned()))
                    })
                    .filter(|n| {
                        n == "word/document.xml"
                            || (n.starts_with("word/header") && n.ends_with(".xml"))
                            || (n.starts_with("word/footer") && n.ends_with(".xml"))
                    })
                    .collect();
                names.sort();
                for name in names {
                    if let Some(xml) = read_zip_entry_limited(&mut archive, &name)? {
                        let txt = extract_xml_text_tags(&xml, &["t"], &["p", "br", "tr"]);
                        if !txt.is_empty() {
                            parts.push(txt);
                        }
                    }
                }
            }
            "xlsx" => {
                let shared = match read_zip_entry_limited(&mut archive, "xl/sharedStrings.xml")? {
                    Some(xml) => extract_shared_strings(&xml),
                    None => Vec::new(),
                };
                let mut sheets: Vec<String> = (0..archive.len())
                    .filter_map(|i| {
                        archive
                            .by_index(i)
                            .ok()
                            .and_then(|f| f.name().ok().map(|n| n.into_owned()))
                    })
                    .filter(|n| n.starts_with("xl/worksheets/sheet") && n.ends_with(".xml"))
                    .collect();
                sheets.sort();
                for sheet in sheets.into_iter().take(6) {
                    if let Some(xml) = read_zip_entry_limited(&mut archive, &sheet)? {
                        let txt = extract_xlsx_sheet(&xml, &shared);
                        if !txt.is_empty() {
                            parts.push(txt);
                        }
                    }
                }
            }
            "pptx" => {
                let mut slides: Vec<String> = (0..archive.len())
                    .filter_map(|i| {
                        archive
                            .by_index(i)
                            .ok()
                            .and_then(|f| f.name().ok().map(|n| n.into_owned()))
                    })
                    .filter(|n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
                    .collect();
                slides.sort();
                for slide in slides.into_iter().take(20) {
                    if let Some(xml) = read_zip_entry_limited(&mut archive, &slide)? {
                        let txt = extract_xml_text_tags(&xml, &["t"], &["p", "br"]);
                        if !txt.is_empty() {
                            parts.push(txt);
                        }
                    }
                }
            }
            _ => {}
        }

        Ok(ExtractedContent {
            text: parts.join("\n"),
            language_hint: None,
            page_count: 1,
            needs_ocr: false,
            metadata: json!({ "source": "ooxml_xml", "ext": ext }),
        })
    }
}
