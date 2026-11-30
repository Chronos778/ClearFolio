use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::db::{Database, IndexedFileRow};
use crate::error::{EngineError, EngineResult};
use crate::traits::{Embedder, EmbeddingRecord, Modality, VectorIndex};

pub const LOCAL_EMBEDDER_MODEL_ID: &str = "clearfolio-hash-128-v1";
pub const LOCAL_EMBEDDER_DIMS: usize = 128;

/// Deterministic, zero-network 128-D feature embedder supporting both text
/// (with synonym expansion + char trigrams) and RGB image color/spatial histograms.
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalFeatureEmbedder;

impl LocalFeatureEmbedder {
    pub fn new() -> Self {
        Self
    }

    fn hash_token(token: &str) -> usize {
        let mut h: u64 = 0xcbf29ce484222325;
        for b in token.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        (h as usize) % LOCAL_EMBEDDER_DIMS
    }

    fn sign_token(token: &str) -> f32 {
        let mut h: u64 = 0x811c9dc5;
        for b in token.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x01000193);
        }
        if h.is_multiple_of(2) { 1.0 } else { -1.0 }
    }

    fn expand_synonyms(tok: &str) -> &'static [&'static str] {
        match tok {
            "flight" | "airline" | "boarding" | "pnr" => {
                &["ticket", "travel", "boarding", "flight"]
            }
            "hotel" | "stay" | "room" | "checkin" | "check-in" => {
                &["booking", "hotel", "reservation"]
            }
            "bill" | "invoice" | "gst" | "gstin" => &["invoice", "payment", "amount"],
            "receipt" | "paid" | "pos" | "upi" => &["receipt", "purchase", "payment"],
            "salary" | "paystub" | "payslip" | "wages" => &["payslip", "salary", "earnings"],
            "tax" | "itr" | "w2" | "1099" | "tds" => &["tax", "return", "assessment"],
            "nda" | "agreement" | "contract" => &["contract", "agreement", "legal"],
            "cv" | "resume" => &["resume", "experience", "education"],
            "blue" | "cyan" | "azure" => &["img_color_blue"],
            "red" | "crimson" => &["img_color_red"],
            "green" | "emerald" => &["img_color_green"],
            _ => &[],
        }
    }

    fn l2_normalize(mut vec: Vec<f32>) -> Vec<f32> {
        let norm: f32 = vec.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            for v in &mut vec {
                *v /= norm;
            }
        }
        vec
    }
}

impl Embedder for LocalFeatureEmbedder {
    fn model_id(&self) -> &str {
        LOCAL_EMBEDDER_MODEL_ID
    }

    fn dims(&self) -> usize {
        LOCAL_EMBEDDER_DIMS
    }

    fn embed_text(&self, texts: &[&str]) -> EngineResult<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(texts.len());
        for text in texts {
            let mut vec = vec![0.0f32; LOCAL_EMBEDDER_DIMS];
            let lower = text.to_ascii_lowercase();
            for raw_tok in lower.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_') {
                if raw_tok.len() < 2 {
                    continue;
                }
                let idx = Self::hash_token(raw_tok);
                vec[idx] += 1.5 * Self::sign_token(raw_tok);

                for syn in Self::expand_synonyms(raw_tok) {
                    let sidx = Self::hash_token(syn);
                    vec[sidx] += 1.1 * Self::sign_token(syn);
                }

                // Character trigrams for fuzzy/stem matching
                let bytes = raw_tok.as_bytes();
                if bytes.len() >= 3 {
                    for win in bytes.windows(3) {
                        if let Ok(tri) = std::str::from_utf8(win) {
                            let tidx = Self::hash_token(tri);
                            vec[tidx] += 0.45 * Self::sign_token(tri);
                        }
                    }
                }
            }
            out.push(Self::l2_normalize(vec));
        }
        Ok(out)
    }

    fn embed_image_rgb(&self, width: u32, height: u32, rgb: &[u8]) -> EngineResult<Vec<f32>> {
        if width == 0 || height == 0 || rgb.len() < 3 {
            return Err(EngineError::actionable(
                "E_EMPTY_IMAGE",
                "Cannot embed an empty image buffer.",
                format!("Got {}x{} ({} bytes).", width, height, rgb.len()),
                "Verify the image file is readable and non-empty.",
            ));
        }

        let mut vec = vec![0.0f32; LOCAL_EMBEDDER_DIMS];
        let mut r_sum = 0.0f64;
        let mut g_sum = 0.0f64;
        let mut b_sum = 0.0f64;
        let mut count = 0usize;

        for px in rgb.as_chunks::<3>().0 {
            let r = px[0] as usize;
            let g = px[1] as usize;
            let b = px[2] as usize;
            r_sum += r as f64;
            g_sum += g as f64;
            b_sum += b as f64;
            count += 1;

            // 4x4x4 quantized color bin mapped into first 64 dims
            let bin = ((r >> 6) << 4) | ((g >> 6) << 2) | (b >> 6);
            vec[bin % 64] += 1.0;
        }

        if count > 0 {
            let r_avg = r_sum / count as f64;
            let g_avg = g_sum / count as f64;
            let b_avg = b_sum / count as f64;
            // Dominant color semantic anchors shared with text queries ("blue", "red", "green")
            if b_avg > r_avg * 1.25 && b_avg > g_avg * 1.1 {
                let idx = Self::hash_token("img_color_blue");
                vec[idx] += (count as f32) * 0.6 * Self::sign_token("img_color_blue");
            }
            if r_avg > g_avg * 1.25 && r_avg > b_avg * 1.25 {
                let idx = Self::hash_token("img_color_red");
                vec[idx] += (count as f32) * 0.6 * Self::sign_token("img_color_red");
            }
            if g_avg > r_avg * 1.2 && g_avg > b_avg * 1.2 {
                let idx = Self::hash_token("img_color_green");
                vec[idx] += (count as f32) * 0.6 * Self::sign_token("img_color_green");
            }
            // Aspect ratio & brightness features in dims 64..70
            vec[64] = (width as f32 / height as f32) * (count as f32 * 0.1);
            vec[65] = ((r_avg + g_avg + b_avg) / (3.0 * 255.0)) as f32 * (count as f32 * 0.2);
        }

        Ok(Self::l2_normalize(vec))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HybridSearchHit {
    pub file_id: i64,
    pub path: String,
    pub file_name: String,
    pub doc_type: String,
    pub score: f64,
    pub fts_rank: Option<f64>,
    pub vector_score: Option<f32>,
    pub snippet: String,
    pub matched_modalities: Vec<String>,
}

/// Indexes text (and optional image/transcript) embeddings for an indexed file.
pub fn index_file_embeddings(
    db: &Database,
    file: &IndexedFileRow,
    extracted_text: &str,
    embedder: &dyn Embedder,
) -> EngineResult<()> {
    let mut combined = String::with_capacity(file.file_name.len() + extracted_text.len() + 64);
    combined.push_str(&file.file_name);
    combined.push(' ');
    combined.push_str(&file.doc_type);
    combined.push(' ');
    combined.push_str(extracted_text);

    let vecs = embedder.embed_text(&[combined.as_str()])?;
    if let Some(vec) = vecs.into_iter().next() {
        db.upsert_embedding(EmbeddingRecord {
            file_id: file.id,
            modality: Modality::Text,
            model_id: embedder.model_id().to_string(),
            vector: vec,
        })?;
    }

    // If it's an image file, also store an image-modality embedding from a fast thumbnail
    if matches!(
        file.extension.as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tiff" | "tif"
    ) && let Ok(img) = image::open(Path::new(&file.path))
    {
        let thumb = img.thumbnail(64, 64).to_rgb8();
        if let Ok(img_vec) = embedder.embed_image_rgb(thumb.width(), thumb.height(), thumb.as_raw())
        {
            db.upsert_embedding(EmbeddingRecord {
                file_id: file.id,
                modality: Modality::Image,
                model_id: embedder.model_id().to_string(),
                vector: img_vec,
            })?;
        }
    }

    Ok(())
}

/// Backfills embeddings for any indexed files that lack current-model embeddings.
pub fn backfill_stale_embeddings(db: &Database, embedder: &dyn Embedder) -> EngineResult<usize> {
    let stale_ids = db.stale_file_ids(embedder.model_id(), Modality::Text)?;
    let mut updated = 0usize;
    for fid in stale_ids {
        if let Some((file, text)) = db.get_indexed_file_with_text(fid)? {
            index_file_embeddings(db, &file, &text, embedder)?;
            updated += 1;
        }
    }
    Ok(updated)
}

/// Runs Reciprocal Rank Fusion (RRF) over SQLite FTS5 keyword search and vector cosine similarity.
pub fn hybrid_search(
    db: &Database,
    query: &str,
    limit: usize,
    embedder: &dyn Embedder,
) -> EngineResult<Vec<HybridSearchHit>> {
    let trimmed = query.trim();
    if trimmed.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }

    let candidate_k = (limit * 3).max(20);
    let fts_hits = db.search_fts(trimmed, candidate_k).unwrap_or_default();

    let query_vecs = embedder.embed_text(&[trimmed])?;
    let q_vec = query_vecs.first().map(Vec::as_slice).unwrap_or(&[]);

    let text_vec_hits = db
        .query_cosine(embedder.model_id(), Modality::Text, q_vec, candidate_k)
        .unwrap_or_default();
    let img_vec_hits = db
        .query_cosine(embedder.model_id(), Modality::Image, q_vec, candidate_k)
        .unwrap_or_default();
    let tr_vec_hits = db
        .query_cosine(
            embedder.model_id(),
            Modality::Transcript,
            q_vec,
            candidate_k,
        )
        .unwrap_or_default();

    const RRF_K: f64 = 60.0;
    #[derive(Default)]
    struct Accum {
        rrf_score: f64,
        fts_rank: Option<f64>,
        vector_score: Option<f32>,
        snippet: String,
        modalities: Vec<String>,
    }

    let mut acc: HashMap<i64, Accum> = HashMap::new();

    for (rank, hit) in fts_hits.into_iter().enumerate() {
        let entry = acc.entry(hit.file_id).or_default();
        entry.rrf_score += 1.2 / (RRF_K + rank as f64 + 1.0);
        entry.fts_rank = Some(hit.rank);
        entry.modalities.push("fts5".to_string());
    }

    for (modality_name, hits) in [
        ("text_vec", text_vec_hits),
        ("image_vec", img_vec_hits),
        ("transcript_vec", tr_vec_hits),
    ] {
        for (rank, hit) in hits.into_iter().enumerate() {
            if hit.score <= 0.05 {
                continue;
            }
            let entry = acc.entry(hit.file_id).or_default();
            entry.rrf_score += (hit.score as f64) / (RRF_K + rank as f64 + 1.0);
            entry.vector_score = Some(
                entry
                    .vector_score
                    .map_or(hit.score, |prev| prev.max(hit.score)),
            );
            if !entry.modalities.iter().any(|m| m == modality_name) {
                entry.modalities.push(modality_name.to_string());
            }
        }
    }

    let mut ranked: Vec<(i64, Accum)> = acc.into_iter().collect();
    ranked.sort_by(|a, b| {
        b.1.rrf_score
            .partial_cmp(&a.1.rrf_score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    ranked.truncate(limit);

    let mut results = Vec::with_capacity(ranked.len());
    for (file_id, data) in ranked {
        if let Some((row, text)) = db.get_indexed_file_with_text(file_id)? {
            let snippet = if data.snippet.is_empty() {
                text.chars().take(140).collect()
            } else {
                data.snippet
            };
            results.push(HybridSearchHit {
                file_id,
                path: row.path,
                file_name: row.file_name,
                doc_type: row.doc_type,
                score: data.rrf_score,
                fts_rank: data.fts_rank,
                vector_score: data.vector_score,
                snippet,
                matched_modalities: data.modalities,
            });
        }
    }

    Ok(results)
}
