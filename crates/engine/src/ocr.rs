use std::ptr;

use image::{ImageBuffer, Rgba, imageops::FilterType};
use windows::Globalization::Language;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapBufferAccessMode, BitmapPixelFormat, SoftwareBitmap,
};
use windows::Media::Ocr::OcrEngine as WinOcrEngine;
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::System::WinRT::{IMemoryBufferByteAccess, RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::{HSTRING, Interface};

use crate::error::{EngineError, EngineResult};
use crate::traits::{OcrEngine, OcrLanguage, OcrResult, RasterPage};

fn ensure_winrt_mta() -> EngineResult<()> {
    let hr = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    match hr {
        Ok(()) => Ok(()),
        Err(e) if e.code() == S_OK || e.code() == S_FALSE || e.code() == RPC_E_CHANGED_MODE => {
            Ok(())
        }
        Err(e) => Err(EngineError::actionable(
            "E_WINRT_INIT",
            "Failed to initialize Windows Runtime for OCR.",
            e.to_string(),
            "Run inside a standard Windows desktop or worker thread.",
        )),
    }
}

fn lang_matches(available_tag: &str, requested_tag: &str) -> bool {
    let avail = available_tag.trim().to_ascii_lowercase();
    let req = requested_tag.trim().to_ascii_lowercase();
    if avail == req {
        return true;
    }
    let avail_primary = avail.split('-').next().unwrap_or("");
    let req_primary = req.split('-').next().unwrap_or("");
    !avail_primary.is_empty() && avail_primary == req_primary
}

fn downscale_bgra_if_needed(page: &RasterPage, max_dim: u32) -> (u32, u32, Vec<u8>) {
    if page.width <= max_dim && page.height <= max_dim {
        return (page.width, page.height, page.bgra8.clone());
    }
    let scale = (max_dim as f64 / page.width.max(page.height) as f64).min(1.0);
    let new_w = ((page.width as f64 * scale).round() as u32).max(1);
    let new_h = ((page.height as f64 * scale).round() as u32).max(1);

    // Convert BGRA -> RGBA for `image` resize, then back to BGRA.
    let mut rgba = Vec::with_capacity(page.bgra8.len());
    for px in page.bgra8.as_chunks::<4>().0 {
        rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    let Some(img) = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(page.width, page.height, rgba)
    else {
        return (page.width, page.height, page.bgra8.clone());
    };
    let resized = image::imageops::resize(&img, new_w, new_h, FilterType::Triangle);
    let mut out = Vec::with_capacity((new_w * new_h * 4) as usize);
    for px in resized.into_raw().as_chunks::<4>().0 {
        out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    (new_w, new_h, out)
}

fn estimate_ocr_confidence(text: &str, line_count: usize) -> f32 {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return 0.0;
    }
    let total_chars = trimmed.chars().count();
    let alnum_or_cjk = trimmed
        .chars()
        .filter(|c| {
            c.is_alphanumeric()
                || ('\u{0900}'..='\u{097F}').contains(c)
                || ('\u{3040}'..='\u{9FFF}').contains(c)
        })
        .count();
    let ratio = alnum_or_cjk as f32 / total_chars.max(1) as f32;
    let length_boost = ((total_chars as f32).min(120.0) / 120.0) * 0.25;
    let line_boost = ((line_count as f32).min(6.0) / 6.0) * 0.15;
    (0.42 + ratio * 0.20 + length_boost + line_boost).clamp(0.05, 0.94)
}

/// Built-in Windows Runtime OCR engine (`Windows.Media.Ocr`).
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsOcrEngine;

impl WindowsOcrEngine {
    pub fn new() -> Self {
        Self
    }

    fn resolve_engine(&self, language_hint: Option<&str>) -> EngineResult<(WinOcrEngine, String)> {
        if let Some(hint) = language_hint {
            let installed = self.available_languages()?;
            let matched_tag = installed
                .iter()
                .find(|l| lang_matches(&l.tag, hint))
                .map(|l| l.tag.clone());

            let Some(tag) = matched_tag else {
                let installed_list: Vec<String> = installed.into_iter().map(|l| l.tag).collect();
                return Err(EngineError::actionable(
                    "E_OCR_LANG_MISSING",
                    format!("Windows OCR does not have a recognizer installed for '{hint}'."),
                    format!(
                        "Available Windows.Media.Ocr languages: [{}].",
                        installed_list.join(", ")
                    ),
                    "Open Windows Settings -> Time & language -> Language & region, add the language with Optical character recognition enabled, or enable RapidOCR in Full/OCR packs.",
                ));
            };

            let lang = Language::CreateLanguage(&HSTRING::from(tag.as_str())).map_err(|e| {
                EngineError::actionable(
                    "E_OCR_LANG_CREATE",
                    format!("Could not instantiate Windows language '{tag}'."),
                    e.to_string(),
                    "Verify the Windows OCR language pack is properly installed.",
                )
            })?;
            let engine = WinOcrEngine::TryCreateFromLanguage(&lang).map_err(|e| {
                EngineError::actionable(
                    "E_OCR_ENGINE_CREATE",
                    format!("Could not create Windows OCR engine for '{tag}'."),
                    e.to_string(),
                    "Reinstall the OCR feature for this language in Windows Settings.",
                )
            })?;
            return Ok((engine, tag));
        }

        if let Ok(engine) = WinOcrEngine::TryCreateFromUserProfileLanguages() {
            let tag = engine
                .RecognizerLanguage()
                .and_then(|l| l.LanguageTag())
                .map(|h| h.to_string())
                .unwrap_or_else(|_| "en-US".to_string());
            return Ok((engine, tag));
        }

        let installed = self.available_languages()?;
        let first = installed.first().ok_or_else(|| {
            EngineError::actionable(
                "E_OCR_NO_LANGUAGES",
                "No Windows.Media.Ocr language packs are installed on this system.",
                "OcrEngine::AvailableRecognizerLanguages returned an empty list.",
                "Install at least one Optical character recognition language feature in Windows Settings.",
            )
        })?;
        let lang = Language::CreateLanguage(&HSTRING::from(first.tag.as_str())).map_err(|e| {
            EngineError::actionable(
                "E_OCR_LANG_CREATE",
                format!(
                    "Could not initialize fallback OCR language '{}'.",
                    first.tag
                ),
                e.to_string(),
                "Check Windows Language settings.",
            )
        })?;
        let engine = WinOcrEngine::TryCreateFromLanguage(&lang).map_err(|e| {
            EngineError::actionable(
                "E_OCR_ENGINE_CREATE",
                "Could not initialize Windows OCR engine.",
                e.to_string(),
                "Check Windows Language settings.",
            )
        })?;
        Ok((engine, first.tag.clone()))
    }
}

impl OcrEngine for WindowsOcrEngine {
    fn name(&self) -> &'static str {
        "Windows.Media.Ocr"
    }

    fn available_languages(&self) -> EngineResult<Vec<OcrLanguage>> {
        ensure_winrt_mta()?;
        let view = WinOcrEngine::AvailableRecognizerLanguages().map_err(|e| {
            EngineError::actionable(
                "E_OCR_ENUMERATE",
                "Failed to query installed Windows OCR languages.",
                e.to_string(),
                "Verify Windows.Media.Ocr runtime availability on this Windows 10/11 system.",
            )
        })?;
        let count = view.Size().unwrap_or(0);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            if let Ok(lang) = view.GetAt(i) {
                let tag = lang
                    .LanguageTag()
                    .map(|h| h.to_string())
                    .unwrap_or_default();
                let display_name = lang
                    .DisplayName()
                    .map(|h| h.to_string())
                    .unwrap_or_else(|_| tag.clone());
                if !tag.is_empty() {
                    out.push(OcrLanguage {
                        tag,
                        display_name,
                        provider: self.name().to_string(),
                    });
                }
            }
        }
        Ok(out)
    }

    fn missing_languages(&self, required_tags: &[&str]) -> EngineResult<Vec<String>> {
        let installed = self.available_languages()?;
        let mut missing = Vec::new();
        for &req in required_tags {
            if !installed.iter().any(|l| lang_matches(&l.tag, req)) {
                missing.push(req.to_string());
            }
        }
        Ok(missing)
    }

    fn recognize(&self, page: &RasterPage, language_hint: Option<&str>) -> EngineResult<OcrResult> {
        ensure_winrt_mta()?;
        if page.width == 0 || page.height == 0 {
            return Err(EngineError::actionable(
                "E_OCR_EMPTY_IMAGE",
                "Cannot run OCR on an empty image.",
                "Image width or height was zero.",
                "Provide a valid non-empty image or rendered PDF page.",
            ));
        }

        let expected = (page.width as usize) * (page.height as usize) * 4;
        if page.bgra8.len() != expected {
            return Err(EngineError::actionable(
                "E_OCR_BUFFER_SIZE",
                "Raster buffer length does not match image dimensions.",
                format!(
                    "Expected {expected} bytes for {}x{} BGRA8, got {}.",
                    page.width,
                    page.height,
                    page.bgra8.len()
                ),
                "Report this internal rasterization mismatch.",
            ));
        }

        let max_dim = WinOcrEngine::MaxImageDimension().unwrap_or(2600);
        let (w, h, bgra) = downscale_bgra_if_needed(page, max_dim);
        let (engine, tag) = self.resolve_engine(language_hint)?;

        let bitmap = SoftwareBitmap::CreateWithAlpha(
            BitmapPixelFormat::Bgra8,
            w as i32,
            h as i32,
            BitmapAlphaMode::Premultiplied,
        )
        .map_err(|e| {
            EngineError::actionable(
                "E_OCR_BITMAP",
                "Failed to allocate SoftwareBitmap for Windows OCR.",
                e.to_string(),
                "Check image dimensions and available memory.",
            )
        })?;

        {
            let buffer = bitmap
                .LockBuffer(BitmapBufferAccessMode::Write)
                .map_err(|e| {
                    EngineError::actionable(
                        "E_OCR_LOCK_BUFFER",
                        "Failed to lock SoftwareBitmap pixel buffer.",
                        e.to_string(),
                        "Retry OCR operation.",
                    )
                })?;
            let plane = buffer.GetPlaneDescription(0).map_err(|e| {
                EngineError::actionable(
                    "E_OCR_PLANE",
                    "Failed to inspect SoftwareBitmap stride.",
                    e.to_string(),
                    "Retry OCR operation.",
                )
            })?;
            let reference = buffer.CreateReference().map_err(|e| {
                EngineError::actionable(
                    "E_OCR_REF",
                    "Failed to create memory reference on SoftwareBitmap.",
                    e.to_string(),
                    "Retry OCR operation.",
                )
            })?;
            let byte_access: IMemoryBufferByteAccess = reference.cast().map_err(|e| {
                EngineError::actionable(
                    "E_OCR_BYTE_ACCESS",
                    "Failed to acquire IMemoryBufferByteAccess.",
                    e.to_string(),
                    "Retry OCR operation.",
                )
            })?;

            let mut dst_ptr = ptr::null_mut();
            let mut capacity = 0u32;
            unsafe {
                byte_access
                    .GetBuffer(&mut dst_ptr, &mut capacity)
                    .map_err(|e| {
                        EngineError::actionable(
                            "E_OCR_GET_BUFFER",
                            "Failed to get raw SoftwareBitmap pointer.",
                            e.to_string(),
                            "Retry OCR operation.",
                        )
                    })?;
                let src_stride = (w as usize) * 4;
                let dst_stride = (plane.Stride as usize).max(src_stride);
                let required = dst_stride * (h as usize);
                if (capacity as usize) < required {
                    return Err(EngineError::actionable(
                        "E_OCR_CAPACITY",
                        "SoftwareBitmap buffer smaller than expected stride size.",
                        format!("Capacity {capacity} < required {required}."),
                        "Retry OCR on a smaller page scale.",
                    ));
                }
                for row in 0..(h as usize) {
                    let src_row = bgra.as_ptr().add(row * src_stride);
                    let dst_row = dst_ptr.add(row * dst_stride);
                    ptr::copy_nonoverlapping(src_row, dst_row, src_stride);
                }
            }
        }

        let op = engine.RecognizeAsync(&bitmap).map_err(|e| {
            EngineError::actionable(
                "E_OCR_RECOGNIZE",
                "Windows.Media.Ocr failed to start recognition.",
                e.to_string(),
                "Ensure the image is valid and retry.",
            )
        })?;
        let win_res = op.join().map_err(|e| {
            EngineError::actionable(
                "E_OCR_AWAIT",
                "Windows.Media.Ocr failed during text recognition.",
                e.to_string(),
                "Ensure the image is valid and retry.",
            )
        })?;

        let lines_view = win_res.Lines().ok();
        let mut lines = Vec::new();
        if let Some(view) = lines_view {
            let count = view.Size().unwrap_or(0);
            for i in 0..count {
                if let Ok(line) = view.GetAt(i)
                    && let Ok(t) = line.Text()
                {
                    let s = t.to_string();
                    if !s.trim().is_empty() {
                        lines.push(s);
                    }
                }
            }
        }

        let line_count = lines.len();
        let text = if lines.is_empty() {
            win_res.Text().map(|h| h.to_string()).unwrap_or_default()
        } else {
            lines.join("\n")
        };
        let confidence = estimate_ocr_confidence(&text, line_count);

        Ok(OcrResult {
            text,
            language_tag: tag,
            confidence,
            provider: self.name().to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerates_available_ocr_languages_and_reports_missing() {
        let ocr = WindowsOcrEngine::new();
        let langs = ocr.available_languages().expect("enumerate ocr languages");
        assert!(
            !langs.is_empty(),
            "expected at least one OCR language on Windows 11"
        );
        assert!(
            langs
                .iter()
                .any(|l| l.tag.to_ascii_lowercase().starts_with("en"))
        );
        let missing = ocr
            .missing_languages(&["en-US", "xx-ZZ-nonexistent"])
            .expect("missing check");
        assert_eq!(missing, vec!["xx-ZZ-nonexistent".to_string()]);
    }
}
