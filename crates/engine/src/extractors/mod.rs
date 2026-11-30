pub mod image_extract;
pub mod office;
pub mod pdf;
pub mod text_extract;

use std::path::Path;
use std::sync::Arc;

use serde_json::json;

use crate::error::EngineResult;
use crate::traits::{ExtractedContent, Extractor, OcrEngine};

pub use image_extract::ImageExtractor;
pub use office::OfficeExtractor;
pub use pdf::PdfExtractor;
pub use text_extract::TextAndContainerExtractor;

/// Unified extraction pipeline dispatching across PDF, OOXML, images + OCR, and text/container files.
pub struct CompositeExtractor {
    backends: Vec<Box<dyn Extractor>>,
}

impl CompositeExtractor {
    pub fn with_ocr(ocr: Arc<dyn OcrEngine>) -> Self {
        Self {
            backends: vec![
                Box::new(PdfExtractor::new(Arc::clone(&ocr))),
                Box::new(OfficeExtractor),
                Box::new(ImageExtractor::new(ocr)),
                Box::new(TextAndContainerExtractor),
            ],
        }
    }

    pub fn with_pdfium_and_ocr(pdfium_dll: std::path::PathBuf, ocr: Arc<dyn OcrEngine>) -> Self {
        Self {
            backends: vec![
                Box::new(PdfExtractor::with_library_path(
                    pdfium_dll,
                    Arc::clone(&ocr),
                )),
                Box::new(OfficeExtractor),
                Box::new(ImageExtractor::new(ocr)),
                Box::new(TextAndContainerExtractor),
            ],
        }
    }

    pub fn extract_file(&self, path: &Path) -> EngineResult<ExtractedContent> {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        for backend in &self.backends {
            if backend.supports_extension(&ext) {
                return backend.extract(path);
            }
        }
        Ok(ExtractedContent {
            text: path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string(),
            language_hint: None,
            page_count: 1,
            needs_ocr: false,
            metadata: json!({ "source": "filename_fallback", "ext": ext }),
        })
    }
}
