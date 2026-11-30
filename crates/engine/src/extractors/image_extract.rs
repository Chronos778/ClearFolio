use std::path::Path;
use std::sync::Arc;

use image::{DynamicImage, GenericImageView};
use serde_json::json;

use crate::error::{EngineError, EngineResult};
use crate::traits::{ExtractedContent, Extractor, OcrEngine, RasterPage};

fn is_standard_screen_resolution(w: u32, h: u32) -> bool {
    const COMMON: &[(u32, u32)] = &[
        (1280, 720),
        (1366, 768),
        (1440, 900),
        (1536, 864),
        (1600, 900),
        (1920, 1080),
        (1920, 1200),
        (2560, 1080),
        (2560, 1440),
        (2560, 1600),
        (2880, 1800),
        (3440, 1440),
        (3840, 2160),
    ];
    COMMON.contains(&(w, h)) || COMMON.contains(&(h, w))
}

fn estimate_sharpness(img: &DynamicImage) -> f64 {
    let gray = img.to_luma8();
    let (w, h) = gray.dimensions();
    if w < 3 || h < 3 {
        return 0.0;
    }
    let step_x = (w / 128).max(1);
    let step_y = (h / 128).max(1);
    let mut sum_sq = 0.0f64;
    let mut count = 0usize;
    let mut y = 1;
    while y + 1 < h {
        let mut x = 1;
        while x + 1 < w {
            let center = gray.get_pixel(x, y)[0] as f64;
            let lap = (gray.get_pixel(x - 1, y)[0] as f64)
                + (gray.get_pixel(x + 1, y)[0] as f64)
                + (gray.get_pixel(x, y - 1)[0] as f64)
                + (gray.get_pixel(x, y + 1)[0] as f64)
                - 4.0 * center;
            sum_sq += lap * lap;
            count += 1;
            x += step_x;
        }
        y += step_y;
    }
    if count == 0 {
        0.0
    } else {
        sum_sq / count as f64
    }
}

/// Image extractor combining image properties, screenshot heuristics, sharpness metrics, and OCR.
pub struct ImageExtractor {
    ocr: Arc<dyn OcrEngine>,
}

impl ImageExtractor {
    pub fn new(ocr: Arc<dyn OcrEngine>) -> Self {
        Self { ocr }
    }
}

impl Extractor for ImageExtractor {
    fn supports_extension(&self, ext: &str) -> bool {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tif" | "tiff"
        )
    }

    fn extract(&self, path: &Path) -> EngineResult<ExtractedContent> {
        let img = image::open(path).map_err(|e| {
            EngineError::actionable(
                "E_IMAGE_OPEN",
                format!("Failed to decode image '{}'.", path.display()),
                e.to_string(),
                "Ensure the image is an uncorrupted PNG, JPEG, WebP, BMP, or TIFF file.",
            )
        })?;

        let (width, height) = img.dimensions();
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let sharpness = estimate_sharpness(&img);
        let screen_dim_match = is_standard_screen_resolution(width, height);
        let rgba = img.to_rgba8();
        let mut bgra8 = Vec::with_capacity(rgba.as_raw().len());
        for px in rgba.as_raw().as_chunks::<4>().0 {
            bgra8.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }

        let raster = RasterPage {
            width,
            height,
            bgra8,
        };
        let (text, language_hint, ocr_confidence, ocr_warning) =
            match self.ocr.recognize(&raster, None) {
                Ok(res) => (res.text, Some(res.language_tag), res.confidence, None),
                Err(e) => (String::new(), None, 0.0, Some(e.to_string())),
            };

        Ok(ExtractedContent {
            text,
            language_hint,
            page_count: 1,
            needs_ocr: true,
            metadata: json!({
                "source": "image_ocr",
                "ext": ext,
                "width": width,
                "height": height,
                "sharpness": sharpness,
                "screen_resolution_match": screen_dim_match,
                "ocr_confidence": ocr_confidence,
                "ocr_warning": ocr_warning,
            }),
        })
    }
}
