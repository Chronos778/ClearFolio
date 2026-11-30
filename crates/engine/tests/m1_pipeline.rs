use std::fs::File;
use std::io::Write;
use std::sync::Arc;

use engine::classifier::{RouteDisposition, classify_document};
use engine::extractors::CompositeExtractor;
use engine::extractors::pdf::resolve_pdfium_library_path;
use engine::naming::{NamingConfig, build_target_filename};
use engine::ocr::WindowsOcrEngine;
use engine::traits::DocType;
use image::{ImageBuffer, Rgba};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

fn minimal_text_pdf(lines: &[&str]) -> Vec<u8> {
    let mut stream = String::from("BT\n/F1 12 Tf\n50 760 Td\n");
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            stream.push_str("0 -18 Td\n");
        }
        let esc = line
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        stream.push_str(&format!("({esc}) Tj\n"));
    }
    stream.push_str("ET\n");

    let objects = vec![
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n".to_string(),
        "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_string(),
        format!(
            "5 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n",
            stream.len(),
            stream
        ),
    ];

    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for obj in &objects {
        offsets.push(pdf.len());
        pdf.push_str(obj);
    }
    let xref_pos = pdf.len();
    pdf.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objects.len() + 1
    ));
    for off in offsets {
        pdf.push_str(&format!("{off:010} 00000 n \n"));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
        objects.len() + 1
    ));
    pdf.into_bytes()
}

#[test]
fn extracts_and_classifies_pdf_office_and_photo() {
    let dir = TempDir::new().expect("tempdir");
    let ocr = Arc::new(WindowsOcrEngine::new());
    let extractor = CompositeExtractor::with_ocr(ocr);

    // 1) Native PDF invoice (if pdfium.dll is present)
    if resolve_pdfium_library_path().is_some() {
        let pdf_path = dir.path().join("raw_doc.pdf");
        let bytes = minimal_text_pdf(&[
            "TAX INVOICE",
            "Vendor: Northwind Systems Inc",
            "EIN: 84-2201944 USA",
            "Invoice Date: 11/09/2026",
            "Grand Total: $1,234.56",
        ]);
        std::fs::write(&pdf_path, bytes).expect("write pdf");
        let extracted = extractor.extract_file(&pdf_path).expect("extract pdf");
        assert!(!extracted.needs_ocr);
        let decision = classify_document(&pdf_path, &extracted);
        assert_eq!(decision.doc_type, DocType::Invoice);
        assert_eq!(decision.disposition, RouteDisposition::AutoFile);
        assert_eq!(decision.fields.date_iso.as_deref(), Some("2026-11-09"));
        let renamed = build_target_filename(&pdf_path, &decision, &NamingConfig::default());
        assert_eq!(
            renamed,
            "Northwind Systems Inc - Invoice - $1,234.56 - 2026-11-09.pdf"
        );
    }

    // 2) OOXML .docx contract
    let docx_path = dir.path().join("draft.docx");
    {
        let f = File::create(&docx_path).expect("docx");
        let mut zip = ZipWriter::new(f);
        let opts = SimpleFileOptions::default();
        zip.start_file("word/document.xml", opts).expect("entry");
        zip.write_all(
            br#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>MASTER SERVICE CONTRACT AGREEMENT</w:t></w:r></w:p><w:p><w:r><w:t>Whereas terms and conditions and governing law apply. Signature dated 2026-11-09.</w:t></w:r></w:p></w:body></w:document>"#,
        )
        .expect("write xml");
        zip.finish().expect("finish");
    }
    let docx_ext = extractor.extract_file(&docx_path).expect("extract docx");
    let docx_dec = classify_document(&docx_path, &docx_ext);
    assert_eq!(docx_dec.doc_type, DocType::Contract);
    assert_eq!(docx_dec.disposition, RouteDisposition::AutoFile);

    // 3) Clean photo PNG -> classified as Photo without crash
    let img_path = dir.path().join("IMG_9911.png");
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
        ImageBuffer::from_pixel(800, 600, Rgba([40, 110, 150, 255]));
    img.save(&img_path).expect("save png");
    let img_ext = extractor.extract_file(&img_path).expect("extract png");
    let img_dec = classify_document(&img_path, &img_ext);
    assert_eq!(img_dec.doc_type, DocType::Photo);
}
