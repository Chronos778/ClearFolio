use std::fs;

use engine::db::{Database, IndexedFileInput};
use engine::duplicates::detect_duplicates;
use engine::media::LocalAudioTranscriber;
use engine::search::{
    LocalFeatureEmbedder, backfill_stale_embeddings, hybrid_search, index_file_embeddings,
};
use engine::traits::{Embedder, EmbeddingRecord, Modality, Transcriber, VectorIndex};
use tempfile::TempDir;

#[test]
fn hybrid_search_combines_fts5_and_semantic_synonym_vectors() {
    let dir = TempDir::new().expect("tempdir");
    let db = Database::open(&dir.path().join("index.db")).expect("db");
    let embedder = LocalFeatureEmbedder::new();

    let id1 = db
        .upsert_file(&IndexedFileInput {
            volume_serial: Some(1),
            file_id_high: Some(0),
            file_id_low: Some(11),
            path: "C:\\Docs\\indigo_boarding_pass.pdf".to_string(),
            file_name: "indigo_boarding_pass.pdf".to_string(),
            extension: "pdf".to_string(),
            size_bytes: 1024,
            mtime_ns: 1_700_000_000,
            blake3: "hash_boarding".to_string(),
            doc_type: "ticket".to_string(),
            extracted_text: "IndiGo Boarding Pass PNR XY9988 Seat 14A Delhi to Bengaluru"
                .to_string(),
            metadata_json: "{}".to_string(),
        })
        .expect("insert 1");

    let id2 = db
        .upsert_file(&IndexedFileInput {
            volume_serial: Some(1),
            file_id_high: Some(0),
            file_id_low: Some(12),
            path: "C:\\Docs\\acme_invoice.pdf".to_string(),
            file_name: "acme_invoice.pdf".to_string(),
            extension: "pdf".to_string(),
            size_bytes: 2048,
            mtime_ns: 1_700_000_100,
            blake3: "hash_invoice".to_string(),
            doc_type: "invoice".to_string(),
            extracted_text: "Acme Corp Tax Invoice GSTIN 27AABCU9603R1ZM INR 12,000.00".to_string(),
            metadata_json: "{}".to_string(),
        })
        .expect("insert 2");

    let updated = backfill_stale_embeddings(&db, &embedder).expect("backfill");
    assert_eq!(updated, 2);

    // Semantic synonym query: "flight" is not literally in the boarding pass text,
    // so FTS5 alone wouldn't match it, but vector synonym expansion finds id1!
    let flight_hits = hybrid_search(&db, "flight", 5, &embedder).expect("flight search");
    assert!(!flight_hits.is_empty());
    assert_eq!(flight_hits[0].file_id, id1);
    assert!(
        flight_hits[0]
            .matched_modalities
            .contains(&"text_vec".to_string())
    );

    // Exact keyword + vector query
    let acme_hits = hybrid_search(&db, "Acme", 5, &embedder).expect("acme search");
    assert!(!acme_hits.is_empty());
    assert_eq!(acme_hits[0].file_id, id2);
    assert!(
        acme_hits[0]
            .matched_modalities
            .contains(&"fts5".to_string())
    );
}

#[test]
fn image_rgb_embedding_distinguishes_dominant_colors() {
    let embedder = LocalFeatureEmbedder::new();
    let blue_rgb = [10u8, 40, 230].repeat(16);
    let red_rgb = [230u8, 20, 20].repeat(16);

    let blue_vec = embedder.embed_image_rgb(4, 4, &blue_rgb).expect("blue vec");
    let red_vec = embedder.embed_image_rgb(4, 4, &red_rgb).expect("red vec");
    let q_blue = embedder
        .embed_text(&["blue"])
        .expect("q_blue")
        .pop()
        .unwrap();

    let dot = |a: &[f32], b: &[f32]| -> f32 { a.iter().zip(b.iter()).map(|(x, y)| x * y).sum() };
    assert!(dot(&q_blue, &blue_vec) > dot(&q_blue, &red_vec));
}

#[test]
fn duplicate_detection_finds_exact_blake3_and_near_duplicates() {
    let dir = TempDir::new().expect("tempdir");
    let db = Database::open(&dir.path().join("index.db")).expect("db");
    let embedder = LocalFeatureEmbedder::new();

    let p_a = dir.path().join("bill.pdf");
    let p_b = dir.path().join("bill (1).pdf");
    let p_c = dir.path().join("bill_v2.pdf");
    fs::write(&p_a, b"same").expect("write a");
    fs::write(&p_b, b"same").expect("write b");
    fs::write(&p_c, b"v2").expect("write c");

    // Two exact duplicates (same blake3)
    let id_a = db
        .upsert_file(&IndexedFileInput {
            volume_serial: Some(1),
            file_id_high: Some(0),
            file_id_low: Some(1),
            path: p_a.display().to_string(),
            file_name: "bill.pdf".to_string(),
            extension: "pdf".to_string(),
            size_bytes: 500,
            mtime_ns: 1,
            blake3: "same_hash_123".to_string(),
            doc_type: "invoice".to_string(),
            extracted_text: "Acme Invoice #101 Total INR 5000".to_string(),
            metadata_json: "{}".to_string(),
        })
        .expect("a");
    let id_b = db
        .upsert_file(&IndexedFileInput {
            volume_serial: Some(1),
            file_id_high: Some(0),
            file_id_low: Some(2),
            path: p_b.display().to_string(),
            file_name: "bill (1).pdf".to_string(),
            extension: "pdf".to_string(),
            size_bytes: 500,
            mtime_ns: 2,
            blake3: "same_hash_123".to_string(),
            doc_type: "invoice".to_string(),
            extracted_text: "Acme Invoice #101 Total INR 5000".to_string(),
            metadata_json: "{}".to_string(),
        })
        .expect("b");
    // Near duplicate (different hash, almost identical text)
    let id_c = db
        .upsert_file(&IndexedFileInput {
            volume_serial: Some(1),
            file_id_high: Some(0),
            file_id_low: Some(3),
            path: p_c.display().to_string(),
            file_name: "bill_v2.pdf".to_string(),
            extension: "pdf".to_string(),
            size_bytes: 510,
            mtime_ns: 3,
            blake3: "different_hash_456".to_string(),
            doc_type: "invoice".to_string(),
            extracted_text: "Acme Invoice #101 Total INR 5000 revised".to_string(),
            metadata_json: "{}".to_string(),
        })
        .expect("c");

    for id in [id_a, id_b, id_c] {
        let (row, txt) = db.get_indexed_file_with_text(id).expect("get").unwrap();
        index_file_embeddings(&db, &row, &txt, &embedder).expect("index");
    }

    let report = detect_duplicates(&db, 0.90).expect("duplicates");
    assert_eq!(report.exact_groups.len(), 1);
    assert_eq!(report.exact_groups[0].files.len(), 2);
    assert!(!report.near_pairs.is_empty());
}

#[test]
fn audio_transcriber_parses_wav_and_indexes_transcript_embedding() {
    let dir = TempDir::new().expect("tempdir");
    let wav_path = dir.path().join("standup_note.wav");

    // Build a valid 1-second 16kHz mono 16-bit PCM WAV header + silence payload
    let sample_rate: u32 = 16_000;
    let data_bytes: u32 = sample_rate * 2;
    let riff_size: u32 = 36 + data_bytes;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    wav.resize(44 + data_bytes as usize, 0);
    fs::write(&wav_path, &wav).expect("write wav");

    let transcriber = LocalAudioTranscriber::new();
    let transcript = transcriber.transcribe(&wav_path).expect("transcribe");
    assert_eq!(transcript.segments.len(), 1);
    assert_eq!(transcript.segments[0].end_ms, 1000);
    assert!(transcript.full_text.contains("1.0s"));

    let db = Database::open(&dir.path().join("index.db")).expect("db");
    let embedder = LocalFeatureEmbedder::new();
    let fid = db
        .upsert_file(&IndexedFileInput {
            volume_serial: Some(1),
            file_id_high: Some(0),
            file_id_low: Some(99),
            path: wav_path.display().to_string(),
            file_name: "standup_note.wav".to_string(),
            extension: "wav".to_string(),
            size_bytes: wav.len() as u64,
            mtime_ns: 1,
            blake3: "wav_hash".to_string(),
            doc_type: "recording".to_string(),
            extracted_text: transcript.full_text.clone(),
            metadata_json: "{}".to_string(),
        })
        .expect("insert wav");

    let vec = embedder
        .embed_text(&[transcript.full_text.as_str()])
        .expect("embed")
        .pop()
        .unwrap();
    db.upsert_embedding(EmbeddingRecord {
        file_id: fid,
        modality: Modality::Transcript,
        model_id: embedder.model_id().to_string(),
        vector: vec,
    })
    .expect("upsert transcript vec");

    let hits = hybrid_search(&db, "recording 16000", 5, &embedder).expect("search");
    assert_eq!(hits[0].file_id, fid);
}
