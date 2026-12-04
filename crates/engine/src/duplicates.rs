use serde::{Deserialize, Serialize};

use crate::db::{Database, IndexedFileRow};
use crate::error::EngineResult;
use crate::search::LOCAL_EMBEDDER_MODEL_ID;
use crate::traits::Modality;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExactDuplicateGroup {
    pub blake3: String,
    pub size_bytes: u64,
    pub files: Vec<IndexedFileRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NearDuplicatePair {
    pub file_a: IndexedFileRow,
    pub file_b: IndexedFileRow,
    pub similarity: f32,
    pub modality: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateReport {
    pub exact_groups: Vec<ExactDuplicateGroup>,
    pub near_pairs: Vec<NearDuplicatePair>,
}

fn decode_f32_le_blob(blob: &[u8]) -> Option<Vec<f32>> {
    if !blob.len().is_multiple_of(4) {
        return None;
    }
    Some(
        blob.as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect(),
    )
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

/// Finds exact BLAKE3 duplicate groups and near-duplicate pairs above `near_threshold`.
pub fn detect_duplicates(db: &Database, near_threshold: f32) -> EngineResult<DuplicateReport> {
    let exact_groups: Vec<ExactDuplicateGroup> = db
        .find_exact_duplicate_groups()?
        .into_iter()
        .filter_map(|mut g| {
            g.files.retain(|f| std::path::Path::new(&f.path).exists());
            (g.files.len() > 1).then_some(g)
        })
        .collect();
    let rows = db.list_embeddings_for_model(LOCAL_EMBEDDER_MODEL_ID, Modality::Text)?;

    let mut decoded: Vec<(i64, Vec<f32>)> = rows
        .into_iter()
        .filter_map(|(fid, blob)| decode_f32_le_blob(&blob).map(|v| (fid, v)))
        .collect();
    decoded.truncate(500);

    let mut near_pairs = Vec::new();
    for i in 0..decoded.len() {
        for j in (i + 1)..decoded.len() {
            let sim = dot(&decoded[i].1, &decoded[j].1);
            if sim >= near_threshold
                && let (Some((fa, _)), Some((fb, _))) = (
                    db.get_indexed_file_with_text(decoded[i].0)?,
                    db.get_indexed_file_with_text(decoded[j].0)?,
                )
            {
                if fa.blake3 == fb.blake3
                    || !std::path::Path::new(&fa.path).exists()
                    || !std::path::Path::new(&fb.path).exists()
                {
                    continue;
                }
                near_pairs.push(NearDuplicatePair {
                    file_a: fa,
                    file_b: fb,
                    similarity: sim,
                    modality: "text".to_string(),
                });
            }
        }
    }

    near_pairs.sort_by(|a, b| {
        b.similarity
            .partial_cmp(&a.similarity)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    Ok(DuplicateReport {
        exact_groups,
        near_pairs,
    })
}
