use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Arc;

use cosmic_text::{Attrs, Buffer, Color as CtColor, FontSystem, Metrics, Shaping, SwashCache};
use engine::classifier::Currency;
use engine::traits::DocType;
use image::{ImageBuffer, Rgb, Rgba, RgbaImage, codecs::jpeg::JpegEncoder};
use krilla::Document;
use krilla::color::rgb;
use krilla::geom::Point;
use krilla::image::Image as KrillaImage;
use krilla::page::PageSettings;
use krilla::paint::Fill;
use krilla::text::{Font as KrillaFont, TextDirection};
use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};
use serde::{Deserialize, Serialize};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalSample {
    pub id: String,
    pub rel_path: String,
    pub expected_type: DocType,
    pub expected_language: String,
    pub expected_vendor: Option<String>,
    pub expected_amount_minor: Option<i64>,
    pub expected_currency: Option<Currency>,
    pub expected_date_iso: Option<String>,
    pub degraded: bool,
    pub format_kind: String,
    pub expect_not_sure: bool,
}

struct FontPack {
    latin: KrillaFont,
    devanagari: KrillaFont,
    japanese: KrillaFont,
    font_system: FontSystem,
    swash_cache: SwashCache,
}

impl FontPack {
    fn load() -> Result<Self, String> {
        let fonts_dir = Path::new(r"C:\Windows\Fonts");
        let load_krilla = |candidates: &[&str]| -> Result<KrillaFont, String> {
            for name in candidates {
                let p = fonts_dir.join(name);
                if p.exists() {
                    let bytes =
                        fs::read(&p).map_err(|e| format!("reading {}: {e}", p.display()))?;
                    if let Some(f) = KrillaFont::new(Arc::new(bytes).into(), 0) {
                        return Ok(f);
                    }
                }
            }
            Err(format!(
                "none of {:?} found in C:\\Windows\\Fonts",
                candidates
            ))
        };

        Ok(Self {
            latin: load_krilla(&["segoeui.ttf", "arial.ttf", "calibri.ttf"])?,
            devanagari: load_krilla(&["Nirmala.ttc", "segoeui.ttf"])?,
            japanese: load_krilla(&["YuGothR.ttc", "msgothic.ttc", "segoeui.ttf"])?,
            font_system: FontSystem::new(),
            swash_cache: SwashCache::new(),
        })
    }

    fn font_for_lang(&self, lang: &str) -> KrillaFont {
        match lang {
            "hi" | "mr" => self.devanagari.clone(),
            "ja" => self.japanese.clone(),
            _ => self.latin.clone(),
        }
    }
}

fn render_lines_to_text_pdf(out_path: &Path, lines: &[String], lang: &str, fonts: &FontPack) {
    let mut doc = Document::new();
    let mut page = doc.start_page_with(PageSettings::from_wh(595.0, 842.0).expect("A4"));
    let mut surface = page.surface();
    surface.set_fill(Some(Fill {
        paint: rgb::Color::new(18, 24, 32).into(),
        ..Default::default()
    }));
    let font = fonts.font_for_lang(lang);
    let mut y = 64.0f32;
    for line in lines {
        if !line.trim().is_empty() {
            surface.draw_text(
                Point::from_xy(48.0, y),
                font.clone(),
                13.0,
                line,
                false,
                TextDirection::Auto,
            );
        }
        y += 22.0;
        if y > 790.0 {
            break;
        }
    }
    surface.finish();
    page.finish();
    let bytes = doc.finish().expect("krilla finish");
    fs::write(out_path, bytes).expect("write pdf");
}

fn render_lines_to_rgba(
    lines: &[String],
    width: u32,
    height: u32,
    font_size: f32,
    bg: [u8; 3],
    fg: [u8; 3],
    fonts: &mut FontPack,
) -> RgbaImage {
    let mut img: RgbaImage =
        ImageBuffer::from_pixel(width, height, Rgba([bg[0], bg[1], bg[2], 255]));
    let text = lines.join("\n");
    let metrics = Metrics::new(font_size, font_size * 1.45);
    let mut buffer = Buffer::new(&mut fonts.font_system, metrics);
    buffer.set_size(Some((width - 64) as f32), Some((height - 64) as f32));
    let attrs = Attrs::new();
    buffer.set_text(&text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(&mut fonts.font_system, true);

    let ct_fg = CtColor::rgb(fg[0], fg[1], fg[2]);
    let pad_x = 32i32;
    let pad_y = 32i32;

    for run in buffer.layout_runs() {
        let base_y = pad_y + run.line_y.round() as i32;
        for glyph in run.glyphs {
            let phys = glyph.physical((0.0, 0.0), 1.0);
            fonts.swash_cache.with_pixels(
                &mut fonts.font_system,
                phys.cache_key,
                ct_fg,
                |gx, gy, color| {
                    let px = pad_x + phys.x + gx;
                    let py = base_y + phys.y + gy;
                    if px < 0 || py < 0 || px >= width as i32 || py >= height as i32 {
                        return;
                    }
                    let a = (color.0 >> 24) & 0xFF;
                    if a == 0 {
                        return;
                    }
                    let alpha = a as f32 / 255.0;
                    let dst = img.get_pixel_mut(px as u32, py as u32);
                    for c in 0..3 {
                        let ch_fg = match c {
                            0 => color.r(),
                            1 => color.g(),
                            _ => color.b(),
                        } as f32;
                        dst[c] = ((dst[c] as f32) * (1.0 - alpha) + ch_fg * alpha)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                    }
                },
            );
        }
    }
    img
}

fn rotate_bilinear(img: &RgbaImage, angle_deg: f32, bg: Rgba<u8>) -> RgbaImage {
    let (w, h) = img.dimensions();
    let mut out = ImageBuffer::from_pixel(w, h, bg);
    let rad = angle_deg.to_radians();
    let cos_a = rad.cos();
    let sin_a = rad.sin();
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;

    for y in 0..h {
        for x in 0..w {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let sx = dx * cos_a + dy * sin_a + cx;
            let sy = -dx * sin_a + dy * cos_a + cy;
            let ix = sx.floor() as i32;
            let iy = sy.floor() as i32;
            if ix >= 0 && iy >= 0 && (ix + 1) < w as i32 && (iy + 1) < h as i32 {
                let fx = sx - ix as f32;
                let fy = sy - iy as f32;
                let p00 = img.get_pixel(ix as u32, iy as u32);
                let p10 = img.get_pixel((ix + 1) as u32, iy as u32);
                let p01 = img.get_pixel(ix as u32, (iy + 1) as u32);
                let p11 = img.get_pixel((ix + 1) as u32, (iy + 1) as u32);
                let mut px = [0u8; 4];
                for c in 0..4 {
                    let top = p00[c] as f32 * (1.0 - fx) + p10[c] as f32 * fx;
                    let bot = p01[c] as f32 * (1.0 - fx) + p11[c] as f32 * fx;
                    px[c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
                }
                out.put_pixel(x, y, Rgba(px));
            }
        }
    }
    out
}

fn augment_photo_degradation(img: &RgbaImage, rng: &mut StdRng, heavy: bool) -> Vec<u8> {
    let angle = if heavy {
        rng.random_range(-7.5f32..7.5f32)
    } else {
        rng.random_range(-3.2f32..3.2f32)
    };
    let mut warped = rotate_bilinear(img, angle, Rgba([234, 230, 224, 255]));

    // Apply uneven shadow / low-light gradient
    let (w, h) = warped.dimensions();
    let shadow_strength = if heavy { 0.42 } else { 0.22 };
    for y in 0..h {
        for x in 0..w {
            let grad =
                ((x as f32 / w as f32) * 0.6 + (y as f32 / h as f32) * 0.4) * shadow_strength;
            let noise: f32 = rng.random_range(-8.0..8.0);
            let p = warped.get_pixel_mut(x, y);
            for c in 0..3 {
                let v = p[c] as f32 * (1.0 - grad) + noise;
                p[c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    let sigma = if heavy { 1.35 } else { 0.75 };
    let blurred = image::imageops::blur(&warped, sigma);
    let rgb = image::DynamicImage::ImageRgba8(blurred).to_rgb8();
    let mut jpeg_bytes = Vec::new();
    let quality = if heavy { 34 } else { 52 };
    let mut enc = JpegEncoder::new_with_quality(&mut jpeg_bytes, quality);
    enc.encode_image(&rgb).expect("jpeg encode");
    jpeg_bytes
}

fn write_image_only_pdf(out_path: &Path, jpeg_bytes: &[u8]) {
    let mut doc = Document::new();
    let mut page = doc.start_page_with(PageSettings::from_wh(595.0, 842.0).expect("A4"));
    let mut surface = page.surface();
    let kimg =
        KrillaImage::from_jpeg(Arc::new(jpeg_bytes.to_vec()).into(), true).expect("krilla jpeg");
    surface.draw_image(
        kimg,
        krilla::geom::Size::from_wh(595.0, 842.0).expect("size"),
    );
    surface.finish();
    page.finish();
    fs::write(out_path, doc.finish().expect("pdf finish")).expect("write scanned pdf");
}

fn write_docx(out_path: &Path, lines: &[String]) {
    let file = File::create(out_path).expect("create docx");
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default();

    zip.start_file("[Content_Types].xml", opts).expect("zip");
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#,
    )
    .expect("write");

    zip.start_file("_rels/.rels", opts).expect("zip");
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
    )
    .expect("write");

    let mut body = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    );
    for line in lines {
        let escaped = line
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        body.push_str("<w:p><w:r><w:t>");
        body.push_str(&escaped);
        body.push_str("</w:t></w:r></w:p>");
    }
    body.push_str("</w:body></w:document>");
    zip.start_file("word/document.xml", opts).expect("zip");
    zip.write_all(body.as_bytes()).expect("write");
    zip.finish().expect("finish docx");
}

fn write_xlsx(out_path: &Path, rows: &[Vec<String>]) {
    let file = File::create(out_path).expect("create xlsx");
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default();

    zip.start_file("[Content_Types].xml", opts).expect("zip");
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#,
    )
    .expect("write");

    zip.start_file("_rels/.rels", opts).expect("zip");
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#,
    )
    .expect("write");

    zip.start_file("xl/workbook.xml", opts).expect("zip");
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#,
    )
    .expect("write");

    zip.start_file("xl/_rels/workbook.xml.rels", opts)
        .expect("zip");
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#,
    )
    .expect("write");

    let mut sheet = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );
    for (r_idx, row) in rows.iter().enumerate() {
        sheet.push_str(&format!("<row r=\"{}\">", r_idx + 1));
        for val in row {
            let escaped = val
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            sheet.push_str("<c t=\"inlineStr\"><is><t>");
            sheet.push_str(&escaped);
            sheet.push_str("</t></is></c>");
        }
        sheet.push_str("</row>");
    }
    sheet.push_str("</sheetData></worksheet>");
    zip.start_file("xl/worksheets/sheet1.xml", opts)
        .expect("zip");
    zip.write_all(sheet.as_bytes()).expect("write");
    zip.finish().expect("finish xlsx");
}

fn write_wav_stub(out_path: &Path, duration_ms: u32) {
    let sample_rate = 16_000u32;
    let num_samples = (sample_rate * duration_ms) / 1000;
    let data_bytes = num_samples * 2;
    let mut bytes = Vec::with_capacity(44 + data_bytes as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_bytes.to_le_bytes());
    bytes.resize(44 + data_bytes as usize, 0);
    fs::write(out_path, bytes).expect("write wav");
}

fn format_amount_for_locale(minor: i64, cur: Currency, lang: &str) -> String {
    let whole = minor / 100;
    let cents = (minor % 100).abs();
    match cur {
        Currency::Inr => {
            let s = whole.to_string();
            let grouped = if s.len() > 3 {
                let last3 = &s[s.len() - 3..];
                let rest = &s[..s.len() - 3];
                let mut parts = Vec::new();
                let mut i = rest.len();
                while i > 2 {
                    parts.push(&rest[i - 2..i]);
                    i -= 2;
                }
                if i > 0 {
                    parts.push(&rest[..i]);
                }
                parts.reverse();
                format!("{},{}", parts.join(","), last3)
            } else {
                s
            };
            format!("₹{grouped}.{cents:02}")
        }
        Currency::Usd => {
            let s = group_thousands(whole, ',');
            format!("${s}.{cents:02}")
        }
        Currency::Gbp => {
            let s = group_thousands(whole, ',');
            format!("£{s}.{cents:02}")
        }
        Currency::Eur => {
            if matches!(lang, "de" | "es") {
                let s = group_thousands(whole, '.');
                format!("{s},{cents:02} €")
            } else {
                let s = group_thousands(whole, ',');
                format!("€{s}.{cents:02}")
            }
        }
        Currency::Jpy => {
            let s = group_thousands(whole, ',');
            format!("¥{s}")
        }
    }
}

fn group_thousands(whole: i64, sep: char) -> String {
    let s = whole.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(sep);
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

/// Generates a deterministic 665-file synthetic `/eval` corpus (no real personal data).
pub fn generate_eval_corpus(out_dir: &Path) -> Result<Vec<EvalSample>, String> {
    if out_dir.exists() {
        fs::remove_dir_all(out_dir).map_err(|e| format!("clean {}: {e}", out_dir.display()))?;
    }
    fs::create_dir_all(out_dir).map_err(|e| format!("mkdir {}: {e}", out_dir.display()))?;

    let mut fonts = FontPack::load()?;
    let mut rng = StdRng::seed_from_u64(0xCF20_2611_0901);
    let mut samples = Vec::new();
    let mut counter = 0usize;

    let vendors_en = [
        ("Apex Cloud Solutions Pvt Ltd", Currency::Inr),
        ("Kaveri Electronics LLP", Currency::Inr),
        ("Deccan Logistics Pvt Ltd", Currency::Inr),
        ("Sahyadri Agro Pvt Ltd", Currency::Inr),
        ("Northwind Systems Inc", Currency::Usd),
        ("Cascade Timber Corp", Currency::Usd),
        ("Pacific Harbor Cloud Inc", Currency::Usd),
        ("Thames Stationery Ltd", Currency::Gbp),
        ("Albion Hardware Stores Ltd", Currency::Gbp),
        ("Continental Hosting Ltd", Currency::Eur),
    ];
    let vendors_intl: &[(&str, &str, Currency)] = &[
        ("hi", "कावेरी इलेक्ट्रॉनिक्स प्रा. लि.", Currency::Inr),
        ("hi", "भारत क्लाउड सर्विसेज", Currency::Inr),
        ("mr", "सह्याद्री डिजिटल पुणे प्रा. लि.", Currency::Inr),
        ("mr", "डेक्कन ट्रान्सपोर्ट मुंबई", Currency::Inr),
        ("es", "Iberia Soluciones S.L.", Currency::Eur),
        ("es", "Café Solera Madrid S.L.", Currency::Eur),
        ("de", "Alpenblick Software GmbH", Currency::Eur),
        ("de", "Nordwind Energie GmbH", Currency::Eur),
        ("ja", "さくらクラウド株式会社", Currency::Jpy),
        ("ja", "新幹線トラベル株式会社", Currency::Jpy),
    ];

    let dates = [
        (
            "2026-01-18",
            "18/01/2026",
            "01/18/2026",
            "18.01.2026",
            "2026年01月18日",
        ),
        (
            "2026-03-25",
            "25/03/2026",
            "03/25/2026",
            "25.03.2026",
            "2026年03月25日",
        ),
        (
            "2026-05-14",
            "14/05/2026",
            "05/14/2026",
            "14.05.2026",
            "2026年05月14日",
        ),
        (
            "2026-07-09",
            "09/07/2026",
            "07/09/2026",
            "09.07.2026",
            "2026年07月09日",
        ),
        (
            "2026-09-22",
            "22/09/2026",
            "09/22/2026",
            "22.09.2026",
            "2026年09月22日",
        ),
        (
            "2026-11-09",
            "09/11/2026",
            "11/09/2026",
            "09.11.2026",
            "2026年11月09日",
        ),
    ];

    let mut emit_doc = |sub: &str,
                        ext: &str,
                        dt: DocType,
                        lang: &str,
                        vendor: Option<&str>,
                        amount_minor: Option<i64>,
                        cur: Option<Currency>,
                        date_iso: Option<&str>,
                        lines: &[String],
                        degraded: bool,
                        scanned_pdf: bool,
                        expect_not_sure: bool,
                        fonts: &mut FontPack| {
        counter += 1;
        let id = format!("eval_{counter:04}");
        let rel = format!("{sub}/{id}.{ext}");
        let full = out_dir.join(&rel);
        if let Some(p) = full.parent() {
            fs::create_dir_all(p).expect("mkdir sub");
        }

        let format_kind = if ext == "pdf" && scanned_pdf {
            let rgba = render_lines_to_rgba(
                lines,
                1180,
                1500,
                26.0,
                [249, 248, 244],
                [22, 24, 28],
                fonts,
            );
            let jpeg = if degraded {
                augment_photo_degradation(&rgba, &mut rng, false)
            } else {
                let rgb = image::DynamicImage::ImageRgba8(rgba).to_rgb8();
                let mut buf = Vec::new();
                JpegEncoder::new_with_quality(&mut buf, 92)
                    .encode_image(&rgb)
                    .expect("jpeg");
                buf
            };
            write_image_only_pdf(&full, &jpeg);
            "scanned_pdf"
        } else if ext == "pdf" {
            render_lines_to_text_pdf(&full, lines, lang, fonts);
            "text_pdf"
        } else if ext == "jpg" || ext == "png" {
            let rgba = render_lines_to_rgba(
                lines,
                1180,
                1500,
                26.0,
                [247, 245, 240],
                [20, 22, 26],
                fonts,
            );
            if degraded {
                let jpeg = augment_photo_degradation(&rgba, &mut rng, false);
                fs::write(&full, jpeg).expect("write degraded img");
            } else if ext == "png" {
                rgba.save(&full).expect("save png");
            } else {
                image::DynamicImage::ImageRgba8(rgba)
                    .to_rgb8()
                    .save(&full)
                    .expect("save jpg");
            }
            "image"
        } else if ext == "docx" {
            write_docx(&full, lines);
            "docx"
        } else {
            fs::write(&full, lines.join("\n")).expect("write text");
            "text"
        };

        samples.push(EvalSample {
            id,
            rel_path: rel,
            expected_type: dt,
            expected_language: lang.to_string(),
            expected_vendor: vendor.map(str::to_string),
            expected_amount_minor: amount_minor,
            expected_currency: cur,
            expected_date_iso: date_iso.map(str::to_string),
            degraded,
            format_kind: format_kind.to_string(),
            expect_not_sure,
        });
    };

    // 1. Invoices (120): English + 5 target languages, INR/USD/EUR/GBP, native PDF + docx + scanned PDF
    for i in 0..120usize {
        let is_intl = i % 3 == 0;
        let (lang, vendor, cur) = if is_intl {
            vendors_intl[i % vendors_intl.len()]
        } else {
            let (v, c) = vendors_en[i % vendors_en.len()];
            ("en", v, c)
        };
        let d = dates[i % dates.len()];
        let minor = match cur {
            Currency::Inr => 12_345_600 + (i as i64 * 17_525),
            Currency::Jpy => (48_000 + i as i64 * 1_500) * 100,
            _ => 123_456 + (i as i64 * 3_125),
        };
        let sub_minor = (minor as f64 * 0.85).round() as i64;
        let tax_minor = minor - sub_minor;
        let total_str = format_amount_for_locale(minor, cur, lang);
        let sub_str = format_amount_for_locale(sub_minor, cur, lang);
        let tax_str = format_amount_for_locale(tax_minor, cur, lang);

        let lines = match lang {
            "hi" => vec![
                "कर चालान / Tax Invoice".to_string(),
                format!("विक्रेता: {vendor}"),
                format!("बिल नं: INV-{:04}", 2000 + i),
                format!("दिनांक: {}", d.1),
                format!("उप-योग: {sub_str}"),
                format!("कर GST: {tax_str}"),
                format!("कुल राशि: {total_str}"),
            ],
            "mr" => vec![
                "कर देयक / Tax Invoice".to_string(),
                format!("विक्रेता: {vendor}"),
                format!("बिल नं: MR-{:04}", 3000 + i),
                format!("तारीख: {}", d.1),
                format!("कर GST: {tax_str}"),
                format!("एकूण रक्कम: {total_str}"),
            ],
            "es" => vec![
                "FACTURA".to_string(),
                format!("Emisor: {vendor}"),
                format!("Nº Factura: ES-{:04}", 4000 + i),
                format!("Fecha: {}", d.1),
                format!("IVA 21%: {tax_str}"),
                format!("Importe total: {total_str}"),
            ],
            "de" => vec![
                "RECHNUNG".to_string(),
                format!("Firma: {vendor}"),
                format!("Rechnungsnr.: DE-{:04}", 5000 + i),
                format!("Rechnungsdatum: {}", d.3),
                format!("MwSt 19%: {tax_str}"),
                format!("Gesamtbetrag: {total_str}"),
            ],
            "ja" => vec![
                "請求書".to_string(),
                format!("発行元: {vendor}"),
                format!("請求番号: JP-{:04}", 6000 + i),
                format!("発行日: {}", d.4),
                format!("消費税: {tax_str}"),
                format!("合計: {total_str}"),
            ],
            _ => {
                let d_str = if cur == Currency::Usd { d.2 } else { d.1 };
                let locale_tag = if cur == Currency::Usd {
                    "EIN: 84-2201944 USA"
                } else {
                    "GSTIN: 27AADCA1234F1Z5"
                };
                vec![
                    "TAX INVOICE".to_string(),
                    format!("Vendor: {vendor}"),
                    locale_tag.to_string(),
                    format!("Invoice #: INV-{:04}", 1000 + i),
                    format!("Invoice Date: {d_str}"),
                    format!("Subtotal: {sub_str}"),
                    format!("Tax: {tax_str}"),
                    format!("Grand Total: {total_str}"),
                ]
            }
        };

        let (ext, scanned, degraded) = if lang == "en" && i % 2 == 1 {
            ("pdf", true, true)
        } else if i % 5 == 2 {
            ("docx", false, false)
        } else {
            ("pdf", false, false)
        };

        emit_doc(
            "invoices",
            ext,
            DocType::Invoice,
            lang,
            Some(vendor),
            Some(minor),
            Some(cur),
            Some(d.0),
            &lines,
            degraded,
            scanned,
            false,
            &mut fonts,
        );
    }

    // 2. Photographed / scanned receipts (100): >70% degraded + 15 ambiguous-date abstention checks
    for i in 0..100usize {
        if i >= 85 {
            // Ambiguous DD/MM vs MM/DD with NO currency or locale clue -> MUST route to NotSure
            let amb_dates = ["04/05/2026", "07/08/2026", "02/11/2026", "09/10/2026"];
            let lines = vec![
                "RECEIPT".to_string(),
                "Vendor: Metro Supply".to_string(),
                format!("Date: {}", amb_dates[i % amb_dates.len()]),
                format!("Total: {:.2}", 45.50 + i as f64),
            ];
            emit_doc(
                "receipts_ambiguous",
                "jpg",
                DocType::Receipt,
                "en",
                Some("Metro Supply"),
                None,
                None,
                None,
                &lines,
                true,
                false,
                true,
                &mut fonts,
            );
            continue;
        }

        let is_intl = i % 4 == 0;
        let (lang, vendor, cur) = if is_intl {
            vendors_intl[i % vendors_intl.len()]
        } else {
            let (v, c) = vendors_en[i % vendors_en.len()];
            ("en", v, c)
        };
        let d = dates[i % dates.len()];
        let minor = 24_500 + (i as i64 * 875);
        let amt = format_amount_for_locale(minor, cur, lang);
        let lines = match lang {
            "hi" => vec![
                "भुगतान रसीद".to_string(),
                format!("दुकान: {vendor}"),
                format!("दिनांक: {}", d.1),
                format!("कुल देय: {amt}"),
            ],
            "mr" => vec![
                "पावती".to_string(),
                format!("विक्रेता: {vendor}"),
                format!("तारीख: {}", d.1),
                format!("एकूण: {amt}"),
            ],
            "es" => vec![
                "RECIBO DE COMPRA".to_string(),
                format!("Proveedor: {vendor}"),
                format!("Fecha: {}", d.1),
                format!("Total a pagar: {amt}"),
            ],
            "de" => vec![
                "QUITTUNG / KASSENBON".to_string(),
                format!("Händler: {vendor}"),
                format!("Datum: {}", d.3),
                format!("Endbetrag: {amt}"),
            ],
            "ja" => vec![
                "領収書".to_string(),
                format!("店舗: {vendor}"),
                format!("日付: {}", d.4),
                format!("合計: {amt}"),
            ],
            _ => vec![
                "PAYMENT RECEIPT".to_string(),
                format!("Merchant: {vendor}"),
                "Thank you for shopping".to_string(),
                format!("Date: {}", d.0),
                format!("Amount Paid: {amt}"),
            ],
        };
        let degraded = i % 10 != 0;
        let ext = if i % 3 == 0 { "pdf" } else { "jpg" };
        let scanned_pdf = ext == "pdf";
        // Note: without hi/mr/ja Windows OCR packs installed, degraded non-Latin images must safely route to NotSure
        let expect_not_sure = matches!(lang, "hi" | "mr" | "ja");
        emit_doc(
            "receipts",
            ext,
            DocType::Receipt,
            lang,
            Some(vendor),
            Some(minor),
            Some(cur),
            Some(d.0),
            &lines,
            degraded,
            scanned_pdf,
            expect_not_sure,
            &mut fonts,
        );
    }

    // 3. Bank Statements (45), Tax (40), Payslips (40), Tickets (40), Bookings (35)
    for i in 0..45usize {
        let langs = ["en", "en", "hi", "mr", "es", "de", "ja"];
        let lang = langs[i % langs.len()];
        let cur = match lang {
            "hi" | "mr" => Currency::Inr,
            "es" | "de" => Currency::Eur,
            "ja" => Currency::Jpy,
            _ => {
                if i % 2 == 0 {
                    Currency::Inr
                } else {
                    Currency::Usd
                }
            }
        };
        let bank = match lang {
            "hi" | "mr" => "Sahyadri National Bank",
            "de" => "Nordbank AG",
            "es" => "Banco Solera S.A.",
            "ja" => "さくら銀行",
            _ => "Horizon Reserve Bank",
        };
        let d = dates[i % dates.len()];
        let minor = 45_678_900 + (i as i64 * 10_000);
        let amt = format_amount_for_locale(minor, cur, lang);
        let lines = match lang {
            "hi" => vec![
                "बैंक खाता विवरण".to_string(),
                format!("बैंक: {bank}"),
                "IFSC: SAHY0001234".to_string(),
                format!("दिनांक: {}", d.0),
                format!("Closing Balance: {amt}"),
            ],
            "mr" => vec![
                "बँक खाते विवरण".to_string(),
                format!("बँक: {bank}"),
                "IFSC: SAHY0001234".to_string(),
                format!("तारीख: {}", d.0),
                format!("Closing Balance: {amt}"),
            ],
            "de" => vec![
                "Kontoauszug".to_string(),
                format!("Bank: {bank}"),
                "IBAN: DE89370400440532013000".to_string(),
                format!("Datum: {}", d.3),
                format!("Closing Balance: {amt}"),
            ],
            "es" => vec![
                "Extracto Bancario".to_string(),
                format!("Banco: {bank}"),
                "IBAN: ES9121000418450200051332".to_string(),
                format!("Fecha: {}", d.1),
                format!("Closing Balance: {amt}"),
            ],
            "ja" => vec![
                "取引明細 / 口座残高".to_string(),
                format!("銀行: {bank}"),
                format!("日付: {}", d.4),
                format!("合計: {amt}"),
            ],
            _ => vec![
                "BANK STATEMENT".to_string(),
                format!("Bank: {bank}"),
                "IFSC: HRZN0004102".to_string(),
                format!("Statement Date: {}", d.0),
                format!("Closing Balance: {amt}"),
            ],
        };
        let degraded = lang == "en" && i % 2 == 1;
        emit_doc(
            "statements",
            "pdf",
            DocType::BankStatement,
            lang,
            Some(bank),
            Some(minor),
            Some(cur),
            Some(d.0),
            &lines,
            degraded,
            degraded,
            false,
            &mut fonts,
        );
    }

    // Tax (40)
    for i in 0..40usize {
        let langs = ["en", "en", "hi", "de", "es", "ja"];
        let lang = langs[i % langs.len()];
        let d = dates[i % dates.len()];
        let cur = if lang == "de" || lang == "es" {
            Currency::Eur
        } else if lang == "ja" {
            Currency::Jpy
        } else {
            Currency::Inr
        };
        let minor = 8_500_000 + (i as i64 * 2_500);
        let amt = format_amount_for_locale(minor, cur, lang);
        let lines = match lang {
            "hi" => vec![
                "आयकर विवरणी Form 16".into(),
                "कंपनी: Apex Cloud Solutions Pvt Ltd".into(),
                format!("दिनांक: {}", d.0),
                format!("कुल राशि: {amt}"),
            ],
            "de" => vec![
                "Steuerbescheid Finanzamt".into(),
                "Firma: Alpenblick Software GmbH".into(),
                format!("Datum: {}", d.3),
                format!("Gesamtbetrag: {amt}"),
            ],
            "es" => vec![
                "Declaración de la Renta IRPF".into(),
                "Empresa: Iberia Soluciones S.L.".into(),
                format!("Fecha: {}", d.1),
                format!("Importe total: {amt}"),
            ],
            "ja" => vec![
                "確定申告 / 源泉徴収票".into(),
                "会社名: さくらクラウド株式会社".into(),
                format!("日付: {}", d.4),
                format!("合計: {amt}"),
            ],
            _ => vec![
                "Income Tax Assessment Form 16".into(),
                "Issuer: Central Tax Office".into(),
                format!("Date: {}", d.0),
                format!("Total: {amt}"),
            ],
        };
        let degraded = lang == "en" && i % 2 == 1;
        emit_doc(
            "tax",
            "pdf",
            DocType::Tax,
            lang,
            None,
            Some(minor),
            Some(cur),
            Some(d.0),
            &lines,
            degraded,
            degraded,
            false,
            &mut fonts,
        );
    }

    // Payslips (40)
    for i in 0..40usize {
        let langs = ["en", "hi", "mr", "es", "de", "ja"];
        let lang = langs[i % langs.len()];
        let d = dates[i % dates.len()];
        let cur = match lang {
            "hi" | "mr" => Currency::Inr,
            "es" | "de" => Currency::Eur,
            "ja" => Currency::Jpy,
            _ => Currency::Usd,
        };
        let minor = 320_000 + (i as i64 * 5_000);
        let amt = format_amount_for_locale(minor, cur, lang);
        let lines = match lang {
            "hi" => vec![
                "वेतन पर्ची Payslip".into(),
                "कंपनी: भारत क्लाउड सर्विसेज".into(),
                format!("दिनांक: {}", d.0),
                format!("Net Pay: {amt}"),
            ],
            "mr" => vec![
                "पगार पत्रक Payslip".into(),
                "कंपनी: सह्याद्री डिजिटल पुणे प्रा. लि.".into(),
                format!("तारीख: {}", d.0),
                format!("Net Pay: {amt}"),
            ],
            "es" => vec![
                "Nómina Mensual".into(),
                "Empresa: Iberia Soluciones S.L.".into(),
                format!("Fecha: {}", d.1),
                format!("Net Pay: {amt}"),
            ],
            "de" => vec![
                "Gehaltsabrechnung".into(),
                "Firma: Nordwind Energie GmbH".into(),
                format!("Datum: {}", d.3),
                format!("Net Pay: {amt}"),
            ],
            "ja" => vec![
                "給与明細".into(),
                "会社名: さくらクラウド株式会社".into(),
                format!("日付: {}", d.4),
                format!("合計: {amt}"),
            ],
            _ => vec![
                "Monthly Payslip".into(),
                "Employer: Northwind Systems Inc".into(),
                format!("Date: {}", d.0),
                "Basic Salary: $3,000.00".into(),
                format!("Net Pay: {amt}"),
            ],
        };
        let degraded = lang == "en" && i % 2 == 1;
        emit_doc(
            "payslips",
            "pdf",
            DocType::Payslip,
            lang,
            None,
            Some(minor),
            Some(cur),
            Some(d.0),
            &lines,
            degraded,
            degraded,
            false,
            &mut fonts,
        );
    }

    // Tickets (40) & Bookings (35)
    for i in 0..40usize {
        let d = dates[i % dates.len()];
        let lines = vec![
            "BOARDING PASS / E-TICKET".into(),
            "Airline: Deccan Airway Corp".into(),
            format!("PNR: PNR{:04}", 700 + i),
            "Seat: 14A  Gate: B12  Departure: 09:40".into(),
            format!("Date: {}", d.0),
        ];
        let degraded = i % 4 == 0;
        let ext = if degraded { "jpg" } else { "pdf" };
        emit_doc(
            "tickets",
            ext,
            DocType::Ticket,
            "en",
            Some("Deccan Airway Corp"),
            None,
            None,
            Some(d.0),
            &lines,
            degraded,
            false,
            false,
            &mut fonts,
        );
    }

    for i in 0..35usize {
        let d = dates[i % dates.len()];
        let lines = vec![
            "HOTEL BOOKING CONFIRMATION".into(),
            "Hotel: Cedar Ridge Inn".into(),
            "Reservation Confirmed".into(),
            format!("Check-in: {}  Check-out: 2026-11-12", d.0),
            "Total: $340.00".into(),
        ];
        let degraded = i % 2 == 0;
        emit_doc(
            "bookings",
            "pdf",
            DocType::Booking,
            "en",
            Some("Cedar Ridge Inn"),
            Some(34_000),
            Some(Currency::Usd),
            Some(d.0),
            &lines,
            degraded,
            degraded,
            false,
            &mut fonts,
        );
    }

    // 4. Contracts (30), Resumes (30), IDs (25), Papers (30), Notes (35)
    for i in 0..30usize {
        let d = dates[i % dates.len()];
        let lines = vec![
            "MASTER SERVICE AGREEMENT".into(),
            "This Contract and Agreement sets forth terms and conditions.".into(),
            "Whereas both parties agree to governing law and signature.".into(),
            format!("Date: {}", d.0),
        ];
        let degraded = i % 2 == 1;
        let ext = if i % 2 == 0 { "docx" } else { "pdf" };
        emit_doc(
            "contracts",
            ext,
            DocType::Contract,
            "en",
            None,
            None,
            None,
            Some(d.0),
            &lines,
            degraded,
            degraded,
            false,
            &mut fonts,
        );
    }

    for i in 0..30usize {
        let lines = vec![
            format!("Candidate Resume #{i}"),
            "Curriculum Vitae".into(),
            "Work Experience: Senior Systems Engineer".into(),
            "Education: B.Tech Computer Science".into(),
            "Skills: Rust, SQLite, Windows WinRT".into(),
        ];
        let ext = if i % 3 == 0 { "docx" } else { "pdf" };
        emit_doc(
            "resumes",
            ext,
            DocType::Resume,
            "en",
            None,
            None,
            None,
            None,
            &lines,
            false,
            false,
            false,
            &mut fonts,
        );
    }

    for i in 0..25usize {
        let lines = vec![
            "NATIONAL IDENTITY CARD / PASSPORT".into(),
            format!("Passport No: Z99{:04}", i),
            "National ID Holder".into(),
            "Issued: 2026-01-18".into(),
        ];
        let degraded = i % 2 == 0;
        let ext = if degraded { "jpg" } else { "pdf" };
        emit_doc(
            "ids",
            ext,
            DocType::Id,
            "en",
            None,
            None,
            None,
            Some("2026-01-18"),
            &lines,
            degraded,
            false,
            false,
            &mut fonts,
        );
    }

    for i in 0..30usize {
        let lines = vec![
            format!("Local-First Indexing Paper #{i}"),
            "Abstract".into(),
            "1. Introduction and Methodology".into(),
            "doi: 10.5555/eval.2026.001  et al.".into(),
            "References".into(),
        ];
        let degraded = i % 2 == 1;
        emit_doc(
            "papers",
            "pdf",
            DocType::Paper,
            "en",
            None,
            None,
            None,
            None,
            &lines,
            degraded,
            degraded,
            false,
            &mut fonts,
        );
    }

    for i in 0..35usize {
        let lines = vec![
            format!("CS401 Lecture Notes #{i}"),
            "Study Notes & Action Items".into(),
            "Meeting Notes Agenda: Hybrid BM25 + Cosine Retrieval".into(),
        ];
        let degraded = i % 3 == 0;
        let ext = if degraded { "jpg" } else { "md" };
        emit_doc(
            "notes",
            ext,
            DocType::Notes,
            "en",
            None,
            None,
            None,
            None,
            &lines,
            degraded,
            false,
            false,
            &mut fonts,
        );
    }

    // 5. Screenshots (25) & Clean Photos (20)
    for i in 0..25usize {
        counter += 1;
        let id = format!("eval_{counter:04}");
        let rel = format!("screenshots/{id}.png");
        let full = out_dir.join(&rel);
        fs::create_dir_all(full.parent().expect("p")).expect("mkdir");
        let dims = [(1920, 1080), (1366, 768), (1280, 720)][i % 3];
        let lines = vec![
            "File   Edit   View   Settings   Terminal".to_string(),
            format!("Dashboard - localhost:1420 - Error check #{i}"),
            "PowerShell  Warning: Build completed".to_string(),
        ];
        let rgba = render_lines_to_rgba(
            &lines,
            dims.0,
            dims.1,
            28.0,
            [24, 28, 34],
            [230, 236, 240],
            &mut fonts,
        );
        rgba.save(&full).expect("save screenshot");
        samples.push(EvalSample {
            id,
            rel_path: rel,
            expected_type: DocType::Screenshot,
            expected_language: "en".to_string(),
            expected_vendor: None,
            expected_amount_minor: None,
            expected_currency: None,
            expected_date_iso: None,
            degraded: false,
            format_kind: "screenshot_png".to_string(),
            expect_not_sure: false,
        });
    }

    for i in 0..20usize {
        counter += 1;
        let id = format!("eval_{counter:04}");
        let rel = format!("photos/{id}.jpg");
        let full = out_dir.join(&rel);
        fs::create_dir_all(full.parent().expect("p")).expect("mkdir");
        let (w, h) = (1600u32, 1200u32);
        let mut img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let r = ((x + i as u32 * 37) % 255) as u8;
            let g = ((y * 2 + 40) % 255) as u8;
            let b = (((x + y) / 4) % 255) as u8;
            *px = Rgb([r, g, b]);
        }
        img.save(&full).expect("save photo");
        samples.push(EvalSample {
            id,
            rel_path: rel,
            expected_type: DocType::Photo,
            expected_language: "en".to_string(),
            expected_vendor: None,
            expected_amount_minor: None,
            expected_currency: None,
            expected_date_iso: None,
            degraded: false,
            format_kind: "photo_jpg".to_string(),
            expect_not_sure: false,
        });
    }

    // 6. Spreadsheets (.xlsx) counted as Statements/Invoices (20)
    for i in 0..20usize {
        counter += 1;
        let id = format!("eval_{counter:04}");
        let rel = format!("spreadsheets/{id}.xlsx");
        let full = out_dir.join(&rel);
        fs::create_dir_all(full.parent().expect("p")).expect("mkdir");
        let d = dates[i % dates.len()];
        let minor = 9_850_000 + (i as i64 * 12_300);
        let amt = format_amount_for_locale(minor, Currency::Inr, "en");
        let rows = vec![
            vec!["TAX INVOICE SUMMARY".to_string()],
            vec![
                "Vendor:".to_string(),
                "Apex Cloud Solutions Pvt Ltd".to_string(),
            ],
            vec!["Invoice Date:".to_string(), d.0.to_string()],
            vec!["Grand Total:".to_string(), amt],
        ];
        write_xlsx(&full, &rows);
        samples.push(EvalSample {
            id,
            rel_path: rel,
            expected_type: DocType::Invoice,
            expected_language: "en".to_string(),
            expected_vendor: Some("Apex Cloud Solutions Pvt Ltd".to_string()),
            expected_amount_minor: Some(minor),
            expected_currency: Some(Currency::Inr),
            expected_date_iso: Some(d.0.to_string()),
            degraded: false,
            format_kind: "xlsx".to_string(),
            expect_not_sure: false,
        });
    }

    // 7. Voice notes (15), Installers (15), Archives (15), Code (20), Junk (15)
    for i in 0..15usize {
        counter += 1;
        let id = format!("eval_{counter:04}");
        let rel = format!("audio/{id}.wav");
        let full = out_dir.join(&rel);
        fs::create_dir_all(full.parent().expect("p")).expect("mkdir");
        write_wav_stub(&full, 800 + (i as u32 * 50));
        samples.push(EvalSample {
            id,
            rel_path: rel,
            expected_type: DocType::Recording,
            expected_language: "en".to_string(),
            expected_vendor: None,
            expected_amount_minor: None,
            expected_currency: None,
            expected_date_iso: None,
            degraded: false,
            format_kind: "wav_stub".to_string(),
            expect_not_sure: true, // Pending M4 Whisper
        });
    }

    let installer_names = ["NodeJS-24-Setup.exe", "7z2409-x64.msi", "Git-2.55-x64.exe"];
    for i in 0..15usize {
        counter += 1;
        let id = format!("eval_{counter:04}");
        let rel = format!(
            "installers/{id}_{}",
            installer_names[i % installer_names.len()]
        );
        let full = out_dir.join(&rel);
        fs::create_dir_all(full.parent().expect("p")).expect("mkdir");
        fs::write(&full, b"MZ\x90\x00\x03\x00\x00\x00").expect("write installer stub");
        samples.push(EvalSample {
            id,
            rel_path: rel,
            expected_type: DocType::Installer,
            expected_language: "en".to_string(),
            expected_vendor: None,
            expected_amount_minor: None,
            expected_currency: None,
            expected_date_iso: None,
            degraded: false,
            format_kind: "installer".to_string(),
            expect_not_sure: false,
        });
    }

    for i in 0..15usize {
        counter += 1;
        let id = format!("eval_{counter:04}");
        let rel = format!("archives/{id}_backup.zip");
        let full = out_dir.join(&rel);
        fs::create_dir_all(full.parent().expect("p")).expect("mkdir");
        let f = File::create(&full).expect("create zip");
        let mut z = ZipWriter::new(f);
        z.start_file("readme.txt", SimpleFileOptions::default())
            .expect("zip");
        z.write_all(format!("archive #{i}").as_bytes())
            .expect("write");
        z.finish().expect("finish");
        samples.push(EvalSample {
            id,
            rel_path: rel,
            expected_type: DocType::Archive,
            expected_language: "en".to_string(),
            expected_vendor: None,
            expected_amount_minor: None,
            expected_currency: None,
            expected_date_iso: None,
            degraded: false,
            format_kind: "archive".to_string(),
            expect_not_sure: false,
        });
    }

    for i in 0..20usize {
        counter += 1;
        let id = format!("eval_{counter:04}");
        let rel = format!("code/{id}.rs");
        let full = out_dir.join(&rel);
        fs::create_dir_all(full.parent().expect("p")).expect("mkdir");
        fs::write(&full, format!("pub fn sample_{i}() -> i32 {{ {i} }}\n")).expect("write rs");
        samples.push(EvalSample {
            id,
            rel_path: rel,
            expected_type: DocType::Code,
            expected_language: "en".to_string(),
            expected_vendor: None,
            expected_amount_minor: None,
            expected_currency: None,
            expected_date_iso: None,
            degraded: false,
            format_kind: "code".to_string(),
            expect_not_sure: false,
        });
    }

    // Junk / unreadable degraded artifacts (15) -> must route to NotSure
    for i in 0..15usize {
        counter += 1;
        let id = format!("eval_{counter:04}");
        let rel = format!("junk/{id}_blob.txt");
        let full = out_dir.join(&rel);
        fs::create_dir_all(full.parent().expect("p")).expect("mkdir");
        fs::write(&full, format!("~~~ random scratch {i} ### ???")).expect("write junk");
        samples.push(EvalSample {
            id,
            rel_path: rel,
            expected_type: DocType::Other,
            expected_language: "en".to_string(),
            expected_vendor: None,
            expected_amount_minor: None,
            expected_currency: None,
            expected_date_iso: None,
            degraded: true,
            format_kind: "junk".to_string(),
            expect_not_sure: true,
        });
    }

    // Write manifest.jsonl
    let manifest_file = File::create(out_dir.join("manifest.jsonl")).map_err(|e| e.to_string())?;
    let mut writer = BufWriter::new(manifest_file);
    for s in &samples {
        serde_json::to_writer(&mut writer, s).map_err(|e| e.to_string())?;
        writeln!(writer).map_err(|e| e.to_string())?;
    }

    Ok(samples)
}
