use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use pdfium_render::prelude::*;
use serde_json::json;

use crate::error::{EngineError, EngineResult};
use crate::traits::{ExtractedContent, Extractor, OcrEngine, RasterPage};

/// Locate `pdfium.dll` from env override, executable directory, or workspace `third_party/pdfium`.
pub fn resolve_pdfium_library_path() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("PDFIUM_DLL_PATH") {
        let p = PathBuf::from(explicit);
        if p.exists() {
            return Some(p);
        }
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside = dir.join("pdfium.dll");
        if beside.exists() {
            return Some(beside);
        }
    }

    let arch_dir = if cfg!(target_arch = "aarch64") {
        "win-arm64"
    } else {
        "win-x64"
    };

    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors().take(5) {
            let candidate = ancestor
                .join("third_party")
                .join("pdfium")
                .join(arch_dir)
                .join("bin")
                .join("pdfium.dll");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }

    let manifest_candidate = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../third_party/pdfium")
        .join(arch_dir)
        .join("bin/pdfium.dll");
    if manifest_candidate.exists() {
        return Some(manifest_candidate);
    }

    None
}

/// PDF extractor backed by `pdfium-render` with automatic page rasterization + OCR fallback for scanned PDFs.
pub struct PdfExtractor {
    dll_path: Option<PathBuf>,
    ocr: Arc<dyn OcrEngine>,
    // PDFium C library calls are not thread-safe across concurrent document renders.
    pdfium_lock: Mutex<()>,
}

impl PdfExtractor {
    pub fn new(ocr: Arc<dyn OcrEngine>) -> Self {
        Self {
            dll_path: resolve_pdfium_library_path(),
            ocr,
            pdfium_lock: Mutex::new(()),
        }
    }

    pub fn with_library_path(dll_path: PathBuf, ocr: Arc<dyn OcrEngine>) -> Self {
        Self {
            dll_path: Some(dll_path),
            ocr,
            pdfium_lock: Mutex::new(()),
        }
    }

    fn bind_pdfium(&self) -> EngineResult<Pdfium> {
        let Some(path) = &self.dll_path else {
            return Err(EngineError::actionable(
                "E_PDFIUM_MISSING",
                "PDFium runtime library (pdfium.dll) could not be located.",
                "Checked PDFIUM_DLL_PATH, the application folder, and third_party/pdfium.",
                "Run `cargo xtask fetch-pdfium` (or bundle pdfium.dll next to the executable).",
            ));
        };

        match Pdfium::bind_to_library(path) {
            Ok(bindings) => Ok(Pdfium::new(bindings)),
            Err(PdfiumError::PdfiumLibraryBindingsAlreadyInitialized) => Ok(Pdfium::default()),
            Err(e) => Err(EngineError::actionable(
                "E_PDFIUM_LOAD",
                format!("Failed to load PDFium library at '{}'.", path.display()),
                format!("{e:?}"),
                "Re-download the matching x64 or ARM64 pdfium.dll via `cargo xtask fetch-pdfium`.",
            )),
        }
    }
}

impl Extractor for PdfExtractor {
    fn supports_extension(&self, ext: &str) -> bool {
        ext.eq_ignore_ascii_case("pdf")
    }

    fn extract(&self, path: &Path) -> EngineResult<ExtractedContent> {
        let _guard = self.pdfium_lock.lock().map_err(|_| {
            EngineError::actionable(
                "E_PDFIUM_LOCK",
                "PDFium synchronization lock was poisoned.",
                "A prior PDF operation panicked while holding the PDFium lock.",
                "Restart the worker process.",
            )
        })?;

        let pdfium = self.bind_pdfium()?;
        let document = pdfium.load_pdf_from_file(path, None).map_err(|e| {
            EngineError::actionable(
                "E_PDF_OPEN",
                format!("Could not open PDF '{}'.", path.display()),
                format!("{e:?}"),
                "Ensure the file is a valid, uncorrupted PDF and not password-protected.",
            )
        })?;

        let page_count = document.pages().len() as u32;
        let max_text_pages = 12usize;
        let mut text_parts = Vec::new();
        for page in document.pages().iter().take(max_text_pages) {
            if let Ok(pt) = page.text() {
                let s = pt.all();
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    text_parts.push(trimmed.to_string());
                }
            }
        }

        let text_layer = text_parts.join("\n");
        let text_chars = text_layer.chars().filter(|c| !c.is_whitespace()).count();
        if text_chars >= 20 {
            return Ok(ExtractedContent {
                text: text_layer,
                language_hint: None,
                page_count,
                needs_ocr: false,
                metadata: json!({
                    "source": "pdf_text_layer",
                    "pages_scanned": page_count.min(max_text_pages as u32),
                }),
            });
        }

        // Scanned / image-only PDF: rasterize first pages and run OCR.
        let render_cfg = PdfRenderConfig::new()
            .set_target_width(1400)
            .set_maximum_height(1800)
            .set_format(PdfBitmapFormat::BGRA)
            .set_clear_color(PdfColor::WHITE)
            .clear_before_rendering(true);

        let mut ocr_texts = Vec::new();
        let mut ocr_conf_sum = 0.0f32;
        let mut ocr_pages = 0usize;
        let mut ocr_lang = None;
        let mut ocr_warning = None;

        for page in document.pages().iter().take(3) {
            let bitmap = page.render_with_config(&render_cfg).map_err(|e| {
                EngineError::actionable(
                    "E_PDF_RASTERIZE",
                    format!("Failed to rasterize PDF page in '{}'.", path.display()),
                    format!("{e:?}"),
                    "Try again or inspect whether the PDF contains corrupted page streams.",
                )
            })?;
            let width = bitmap.width() as u32;
            let height = bitmap.height() as u32;
            let bgra8 = bitmap.as_raw_bytes();
            let raster = RasterPage {
                width,
                height,
                bgra8,
            };
            match self.ocr.recognize(&raster, None) {
                Ok(res) => {
                    if ocr_lang.is_none() {
                        ocr_lang = Some(res.language_tag);
                    }
                    ocr_conf_sum += res.confidence;
                    ocr_pages += 1;
                    if !res.text.trim().is_empty() {
                        ocr_texts.push(res.text);
                    }
                }
                Err(e) => {
                    ocr_warning = Some(e.to_string());
                }
            }
        }

        let avg_conf = if ocr_pages > 0 {
            ocr_conf_sum / ocr_pages as f32
        } else {
            0.0
        };
        let combined = if ocr_texts.is_empty() {
            text_layer
        } else {
            ocr_texts.join("\n")
        };

        Ok(ExtractedContent {
            text: combined,
            language_hint: ocr_lang,
            page_count,
            needs_ocr: true,
            metadata: json!({
                "source": "pdf_raster_ocr",
                "ocr_confidence": avg_conf,
                "ocr_pages": ocr_pages,
                "ocr_warning": ocr_warning,
            }),
        })
    }
}
