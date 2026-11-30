use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::EngineResult;

/// Document taxonomy defined in section 5 of the specification.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DocType {
    Invoice,
    Receipt,
    BankStatement,
    Tax,
    Payslip,
    Id,
    Ticket,
    Booking,
    Contract,
    Resume,
    Paper,
    Notes,
    Screenshot,
    Photo,
    Recording,
    Installer,
    Archive,
    Code,
    Other,
}

impl DocType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Invoice => "invoice",
            Self::Receipt => "receipt",
            Self::BankStatement => "bank_statement",
            Self::Tax => "tax",
            Self::Payslip => "payslip",
            Self::Id => "id",
            Self::Ticket => "ticket",
            Self::Booking => "booking",
            Self::Contract => "contract",
            Self::Resume => "resume",
            Self::Paper => "paper",
            Self::Notes => "notes",
            Self::Screenshot => "screenshot",
            Self::Photo => "photo",
            Self::Recording => "recording",
            Self::Installer => "installer",
            Self::Archive => "archive",
            Self::Code => "code",
            Self::Other => "other",
        }
    }
}

/// Active intelligence tier surfaced in the UI.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum InferenceTier {
    Full,
    Lite,
}

/// Extracted text/metadata returned by an `Extractor` backend.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ExtractedContent {
    pub text: String,
    pub language_hint: Option<String>,
    pub page_count: u32,
    pub needs_ocr: bool,
    pub metadata: serde_json::Value,
}

/// A rasterized page or image buffer passed to OCR/vision backends.
#[derive(Debug, Clone)]
pub struct RasterPage {
    pub width: u32,
    pub height: u32,
    pub bgra8: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OcrLanguage {
    pub tag: String,
    pub display_name: String,
    pub provider: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrResult {
    pub text: String,
    pub language_tag: String,
    pub confidence: f32,
    pub provider: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transcript {
    pub language: Option<String>,
    pub segments: Vec<TranscriptSegment>,
    pub full_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmRequest {
    pub text_excerpt: String,
    pub file_name: String,
    pub locale_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmStructuredOutput {
    pub doc_type: DocType,
    pub vendor: Option<String>,
    pub amount: Option<String>,
    pub currency: Option<String>,
    pub date_iso: Option<String>,
    pub reference: Option<String>,
    pub proposed_name: String,
    pub confidence: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompiledRuleDraft {
    pub description: String,
    pub rule_json: serde_json::Value,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Modality {
    Text,
    Image,
    Transcript,
}

impl Modality {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Transcript => "transcript",
        }
    }
}

#[derive(Debug, Clone)]
pub struct EmbeddingRecord {
    pub file_id: i64,
    pub modality: Modality,
    pub model_id: String,
    pub vector: Vec<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VectorHit {
    pub file_id: i64,
    pub score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileSnapshot {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub mtime_ns: i64,
    pub blake3: String,
    pub volume_serial: u32,
    pub file_id_high: u64,
    pub file_id_low: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlternateStream {
    pub name: String,
    pub data: Vec<u8>,
}

/// Content extractor (PDF text layer, Office XML, metadata).
pub trait Extractor: Send + Sync {
    fn supports_extension(&self, ext: &str) -> bool;
    fn extract(&self, path: &Path) -> EngineResult<ExtractedContent>;
}

/// Swappable OCR engine (`Windows.Media.Ocr`, RapidOCR ONNX, etc.).
pub trait OcrEngine: Send + Sync {
    fn name(&self) -> &'static str;
    fn available_languages(&self) -> EngineResult<Vec<OcrLanguage>>;
    fn missing_languages(&self, required_tags: &[&str]) -> EngineResult<Vec<String>>;
    fn recognize(&self, page: &RasterPage, language_hint: Option<&str>) -> EngineResult<OcrResult>;
}

/// Speech transcription backend (Whisper in M4).
pub trait Transcriber: Send + Sync {
    fn transcribe(&self, audio_path: &Path) -> EngineResult<Transcript>;
}

/// Local LLM backend with grammar-constrained JSON output (M3).
pub trait LocalLlm: Send + Sync {
    fn classify_and_extract(&self, req: &LlmRequest) -> EngineResult<LlmStructuredOutput>;
    fn compile_rule(&self, plain_language: &str) -> EngineResult<CompiledRuleDraft>;
}

/// Embedding encoder backend (M4).
pub trait Embedder: Send + Sync {
    fn model_id(&self) -> &str;
    fn dims(&self) -> usize;
    fn embed_text(&self, texts: &[&str]) -> EngineResult<Vec<Vec<f32>>>;
    fn embed_image_rgb(&self, width: u32, height: u32, rgb: &[u8]) -> EngineResult<Vec<f32>>;
}

/// Vector retrieval store behind brute-force BLOB cosine scan (M0/M4).
pub trait VectorIndex: Send + Sync {
    fn upsert_embedding(&self, record: EmbeddingRecord) -> EngineResult<()>;
    fn query_cosine(
        &self,
        model_id: &str,
        modality: Modality,
        query: &[f32],
        top_k: usize,
    ) -> EngineResult<Vec<VectorHit>>;
    fn stale_file_ids(&self, model_id: &str, modality: Modality) -> EngineResult<Vec<i64>>;
}

/// Safe filesystem operations boundary (implemented by `Win32FileOps` on Windows).
pub trait FileOps: Send + Sync {
    fn snapshot(&self, path: &Path) -> EngineResult<FileSnapshot>;
    fn blake3_file(&self, path: &Path) -> EngineResult<String>;
    fn same_volume(&self, src: &Path, dst: &Path) -> EngineResult<bool>;
    fn move_same_volume(&self, src: &Path, dst: &Path) -> EngineResult<()>;
    fn copy_preserving_metadata(&self, src: &Path, dst: &Path) -> EngineResult<String>;
    fn remove_file(&self, path: &Path) -> EngineResult<()>;
    fn ensure_dir_all(&self, dir: &Path) -> EngineResult<()>;
    fn exists_case_insensitive(&self, path: &Path) -> EngineResult<bool>;
    fn read_ads_streams(&self, path: &Path) -> EngineResult<Vec<AlternateStream>>;
}
