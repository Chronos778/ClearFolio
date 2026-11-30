use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde_json::json;

use crate::error::{EngineError, EngineResult};
use crate::traits::{ExtractedContent, Extractor};

const MAX_TEXT_BYTES: usize = 256 * 1024;

/// Extractor for plain text, markdown, code, email text, and metadata-only containers (installers/archives/audio stubs).
#[derive(Debug, Default, Clone, Copy)]
pub struct TextAndContainerExtractor;

impl Extractor for TextAndContainerExtractor {
    fn supports_extension(&self, ext: &str) -> bool {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "txt"
                | "md"
                | "csv"
                | "json"
                | "log"
                | "eml"
                | "html"
                | "htm"
                | "rs"
                | "ts"
                | "tsx"
                | "js"
                | "py"
                | "go"
                | "java"
                | "cs"
                | "cpp"
                | "h"
                | "exe"
                | "msi"
                | "msix"
                | "appx"
                | "zip"
                | "7z"
                | "rar"
                | "tar"
                | "gz"
                | "wav"
                | "mp3"
                | "m4a"
                | "ogg"
                | "opus"
                | "amr"
        )
    }

    fn extract(&self, path: &Path) -> EngineResult<ExtractedContent> {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let kind = match ext.as_str() {
            "exe" | "msi" | "msix" | "appx" => "installer",
            "zip" | "7z" | "rar" | "tar" | "gz" => "archive",
            "wav" | "mp3" | "m4a" | "ogg" | "opus" | "amr" => "audio",
            "rs" | "ts" | "tsx" | "js" | "py" | "go" | "java" | "cs" | "cpp" | "h" => "code",
            _ => "text",
        };

        if matches!(kind, "installer" | "archive" | "audio") {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            return Ok(ExtractedContent {
                text: stem,
                language_hint: None,
                page_count: 1,
                needs_ocr: false,
                metadata: json!({
                    "source": format!("{kind}_container"),
                    "ext": ext,
                    "pending_whisper": kind == "audio",
                }),
            });
        }

        let file = File::open(path).map_err(|e| EngineError::Io {
            context: format!("reading text file {}", path.display()),
            source: e,
        })?;
        let mut buf = Vec::new();
        let mut limited = file.take(MAX_TEXT_BYTES as u64);
        limited.read_to_end(&mut buf).map_err(|e| EngineError::Io {
            context: format!("reading bytes from {}", path.display()),
            source: e,
        })?;

        let text = String::from_utf8_lossy(&buf).into_owned();
        Ok(ExtractedContent {
            text,
            language_hint: None,
            page_count: 1,
            needs_ocr: false,
            metadata: json!({
                "source": "plain_text",
                "container_kind": kind,
                "ext": ext,
            }),
        })
    }
}
