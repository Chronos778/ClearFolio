use std::fs;
use std::path::Path;

use chrono::Utc;
use engine::classifier::RouteDisposition;
use engine::db::{Database, UserRuleRecord};
use engine::intelligence::{
    StructuredFallbackLlm, classify_with_ensemble, discover_intelligence_status,
};
use engine::rules::{
    RuleDisposition, RuleSpec, compile_plain_language_rule, evaluate_user_rules,
    render_rule_template,
};
use engine::traits::{DocType, ExtractedContent, InferenceTier};
use engine::worker_client::{
    DEFAULT_WORKER_MEMORY_CAP_BYTES, WorkerClient, resolve_worker_executable,
};
use tempfile::TempDir;

#[test]
fn plain_language_rule_compilation_persistence_and_evaluation() {
    let dir = TempDir::new().expect("tempdir");
    let db = Database::open(&dir.path().join("index.db")).expect("db");

    let draft1 = compile_plain_language_rule(
        "Move invoices from Acme Corp over 10000 to Finance/Invoices/Acme",
    )
    .expect("compile rule 1");
    let spec1: RuleSpec = serde_json::from_value(draft1.rule_json.clone()).expect("spec1");
    assert_eq!(spec1.doc_type, Some(DocType::Invoice));
    assert_eq!(spec1.vendor_contains.as_deref(), Some("Acme Corp"));
    assert_eq!(spec1.min_amount_minor, Some(1_000_000));
    assert_eq!(
        spec1.action_dest_subdir.as_deref(),
        Some("Finance/Invoices/Acme")
    );

    let draft2 = compile_plain_language_rule("Never auto-file contracts; send to Not Sure")
        .expect("compile rule 2");
    let spec2: RuleSpec = serde_json::from_value(draft2.rule_json.clone()).expect("spec2");
    assert_eq!(spec2.doc_type, Some(DocType::Contract));
    assert_eq!(spec2.action_disposition, Some(RuleDisposition::NotSure));

    let now = Utc::now().to_rfc3339();
    db.insert_user_rule(&UserRuleRecord {
        id: "r1".to_string(),
        name: "Acme high-value invoices".to_string(),
        plain_language: draft1.description,
        rule_json: draft1.rule_json.to_string(),
        enabled: true,
        priority: 10,
        created_at: now.clone(),
        updated_at: now.clone(),
    })
    .expect("insert r1");
    db.insert_user_rule(&UserRuleRecord {
        id: "r2".to_string(),
        name: "Contracts review".to_string(),
        plain_language: draft2.description,
        rule_json: draft2.rule_json.to_string(),
        enabled: true,
        priority: 20,
        created_at: now.clone(),
        updated_at: now,
    })
    .expect("insert r2");

    let rules = db.list_user_rules(true).expect("list rules");
    assert_eq!(rules.len(), 2);

    let invoice_content = ExtractedContent {
        text: "TAX INVOICE\nAcme Corp Pvt Ltd\nGSTIN: 27AABCU9603R1ZM\nInvoice Date: 2026-04-10\nTotal Amount Due: INR 25,000.00".to_string(),
        language_hint: Some("en".to_string()),
        page_count: 1,
        needs_ocr: false,
        metadata: serde_json::Value::Null,
    };
    let llm = StructuredFallbackLlm;
    let mut decision =
        classify_with_ensemble(Path::new("acme_inv.pdf"), &invoice_content, Some(&llm));
    let m1 = evaluate_user_rules(
        &rules,
        Path::new("acme_inv.pdf"),
        &invoice_content,
        &mut decision,
    )
    .expect("rule r1 should match");
    assert_eq!(m1.rule_id, "r1");
    assert_eq!(m1.dest_subdir.as_deref(), Some("Finance/Invoices/Acme"));
    assert!(decision.evidence.iter().any(|e| e.signal == "user_rule"));

    let rendered = render_rule_template(
        "Inv_{vendor}_{date}_{amount}",
        Path::new("acme_inv.pdf"),
        &decision,
    );
    assert!(rendered.ends_with(".pdf"));
    assert!(rendered.contains("2026-04-10"));

    // Contract should be forced to NotSure by r2
    let contract_content = ExtractedContent {
        text: "NON-DISCLOSURE AGREEMENT\nWhereas the parties hereby agree to governing law and jurisdiction."
            .to_string(),
        language_hint: Some("en".to_string()),
        page_count: 2,
        needs_ocr: false,
        metadata: serde_json::Value::Null,
    };
    let mut c_decision =
        classify_with_ensemble(Path::new("nda.pdf"), &contract_content, Some(&llm));
    let m2 = evaluate_user_rules(
        &rules,
        Path::new("nda.pdf"),
        &contract_content,
        &mut c_decision,
    )
    .expect("rule r2 should match");
    assert_eq!(m2.rule_id, "r2");
    assert_eq!(c_decision.disposition, RouteDisposition::NotSure);
}

#[test]
fn three_signal_ensemble_emits_all_signal_evidence() {
    let content = ExtractedContent {
        text: "INVOICE #INV-2026-88\nBill To: Chronos Labs\nSubtotal: $400.00\nAmount Due: $400.00\nDate: 2026-05-01".to_string(),
        language_hint: Some("en".to_string()),
        page_count: 1,
        needs_ocr: false,
        metadata: serde_json::Value::Null,
    };
    let llm = StructuredFallbackLlm;
    let decision = classify_with_ensemble(Path::new("invoice.pdf"), &content, Some(&llm));
    assert_eq!(decision.doc_type, DocType::Invoice);
    assert_eq!(decision.disposition, RouteDisposition::AutoFile);
    assert!(
        decision
            .evidence
            .iter()
            .any(|e| e.signal == "text_classifier")
    );
    assert!(decision.evidence.iter().any(|e| e.signal == "local_llm"));
}

#[test]
fn intelligence_status_detects_lite_and_full_tiers() {
    let dir = TempDir::new().expect("tempdir");
    let lite = discover_intelligence_status(Some(dir.path()));
    assert_eq!(lite.active_tier, InferenceTier::Lite);
    assert!(!lite.llm_available);
    assert!(!lite.rapidocr_available);

    fs::create_dir_all(dir.path().join("llm")).expect("llm dir");
    fs::write(dir.path().join("llm").join("qwen2.5-3b-q4.gguf"), b"stub").expect("gguf");
    fs::create_dir_all(dir.path().join("rapidocr")).expect("rapid dir");
    fs::write(dir.path().join("rapidocr").join("det.onnx"), b"stub").expect("det");
    fs::write(dir.path().join("rapidocr").join("rec.onnx"), b"stub").expect("rec");

    let full = discover_intelligence_status(Some(dir.path()));
    assert_eq!(full.active_tier, InferenceTier::Full);
    assert!(full.llm_available);
    assert!(full.rapidocr_available);
}

#[test]
fn worker_sidecar_job_object_ping_classify_and_compile_rule() {
    let Some(exe) = resolve_worker_executable() else {
        // When running `cargo test -p engine` alone without building `worker` first,
        // `worker.exe` may not exist yet; workspace CI builds all binaries.
        return;
    };
    let mut client =
        WorkerClient::spawn(&exe, DEFAULT_WORKER_MEMORY_CAP_BYTES).expect("spawn worker");
    let pong = client.ping().expect("ping");
    assert!(pong.ok);
    assert_eq!(pong.message, "pong");

    let caps = client.capabilities().expect("capabilities");
    assert!(!caps.packs.is_empty());

    let decision = client
        .classify(
            Path::new("acme_invoice.pdf"),
            "TAX INVOICE\nAcme Corp\nGSTIN 27AABCU9603R1ZM\nTotal Amount Due: INR 1,200.00",
            Some("en"),
        )
        .expect("worker classify");
    assert_eq!(decision.doc_type, DocType::Invoice);

    let draft = client
        .compile_rule("Move receipts from Swiggy to Food/Receipts")
        .expect("worker compile_rule");
    let spec: RuleSpec = serde_json::from_value(draft.rule_json).expect("rule spec");
    assert_eq!(spec.doc_type, Some(DocType::Receipt));
    assert_eq!(spec.vendor_contains.as_deref(), Some("Swiggy"));

    client.shutdown().expect("shutdown");
}
