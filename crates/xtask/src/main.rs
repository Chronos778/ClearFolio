use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use evalkit::generator::generate_eval_corpus;
use evalkit::runner::{run_m1_eval, write_baseline_json};
use sha2::{Digest, Sha256};

#[derive(Debug, Parser)]
#[command(
    name = "xtask",
    about = "Workspace build, privacy, brand, and eval tasks"
)]
struct XtaskCli {
    #[command(subcommand)]
    cmd: XtaskCmd,
}

#[derive(Debug, Subcommand)]
enum XtaskCmd {
    /// Generate /eval corpus (if missing or --regenerate), run eval, and enforce baseline gates
    Eval {
        #[arg(long)]
        regenerate: bool,
        #[arg(long)]
        update_baseline: bool,
    },
    /// Download and SHA-256 verify pinned bblanchon/pdfium-binaries DLLs into third_party/pdfium
    FetchPdfium {
        #[arg(long, default_value = "win-x64")]
        arch: String,
    },
    /// Fail if any HTTP client crate appears in engine or worker dependency graphs
    CheckPrivacy,
    /// Verify brand.toml stays in sync across tauri.conf.json, cli/Cargo.toml, and UI
    CheckBrand,
    /// Stage a self-contained portable release directory (ClearFolio.exe, worker.exe, clearfolio.exe, pdfium.dll)
    StageRelease {
        #[arg(long, default_value = "win-x64")]
        arch: String,
    },
}

const PDFIUM_RELEASE_TAG: &str = "chromium/8179";
const PDFIUM_X64_SHA256: &str = "836a77c9053f624839c66010cddea7b675628a36b8831d2330178bb169d241b6";
const PDFIUM_ARM64_SHA256: &str =
    "9c659bf0cd9bdefcbf7ec0e4b1675c2961e0fdfd4ce097b411efd9742832fe06";

const FORBIDDEN_HTTP_CRATES: &[&str] = &[
    "reqwest",
    "ureq",
    "hyper",
    "isahc",
    "surf",
    "attohttpc",
    "curl",
    "rustls",
    "native-tls",
    "openssl",
    "tokio-rustls",
    "h2",
    "h3",
    "quinn",
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

fn sha256_file_hex(path: &Path) -> Result<String> {
    let mut f = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn fetch_pdfium(root: &Path, arch: &str) -> Result<()> {
    let (archive_name, expected_sha) = match arch {
        "win-x64" => ("pdfium-win-x64.tgz", PDFIUM_X64_SHA256),
        "win-arm64" => ("pdfium-win-arm64.tgz", PDFIUM_ARM64_SHA256),
        other => bail!("unsupported pdfium arch '{other}' (expected win-x64 or win-arm64)"),
    };

    let base = root.join("third_party/pdfium");
    let dest_dir = base.join(arch);
    let dll_path = dest_dir.join("bin/pdfium.dll");
    let tgz_path = base.join(archive_name);

    if dll_path.exists() && tgz_path.exists() && sha256_file_hex(&tgz_path)? == expected_sha {
        println!("[pdfium] {arch} already present and SHA-256 verified ({expected_sha})");
        return Ok(());
    }

    fs::create_dir_all(&dest_dir)?;
    let url = format!(
        "https://github.com/bblanchon/pdfium-binaries/releases/download/{PDFIUM_RELEASE_TAG}/{archive_name}"
    );
    if !tgz_path.exists() || sha256_file_hex(&tgz_path)? != expected_sha {
        println!("[pdfium] downloading {url}...");
        let status = Command::new("curl.exe")
            .args(["-fSL", &url, "-o"])
            .arg(&tgz_path)
            .status()
            .context("running curl.exe to download pdfium")?;
        if !status.success() {
            bail!("failed downloading {url}");
        }
    }

    let got_sha = sha256_file_hex(&tgz_path)?;
    if got_sha != expected_sha {
        let _ = fs::remove_file(&tgz_path);
        bail!("SHA-256 mismatch for {archive_name}: expected {expected_sha}, got {got_sha}");
    }

    let status = Command::new("tar")
        .arg("-xzf")
        .arg(&tgz_path)
        .arg("-C")
        .arg(&dest_dir)
        .status()
        .context("extracting pdfium archive via tar")?;
    if !status.success() || !dll_path.exists() {
        bail!("failed extracting pdfium.dll into {}", dest_dir.display());
    }

    println!(
        "[pdfium] extracted {} (SHA-256 {got_sha})",
        dll_path.display()
    );
    Ok(())
}

fn check_crate_tree_for_http(crate_name: &str) -> Result<()> {
    let out = Command::new("cargo")
        .args(["tree", "-p", crate_name, "-e", "normal"])
        .output()
        .with_context(|| format!("running cargo tree -p {crate_name}"))?;
    if !out.status.success() {
        bail!(
            "cargo tree -p {crate_name} failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let text = String::from_utf8_lossy(&out.stdout);
    let mut violations = Vec::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        for &banned in FORBIDDEN_HTTP_CRATES {
            let needle = format!("{banned} v");
            if lower.contains(&needle) {
                violations.push(format!("{crate_name}: {line}"));
            }
        }
    }

    if !violations.is_empty() {
        bail!(
            "Privacy gate failed — forbidden network/HTTP crates found:\n{}",
            violations.join("\n")
        );
    }
    println!("[privacy] {crate_name}: OK (0 HTTP/TLS crates in normal graph)");
    Ok(())
}

fn check_brand(root: &Path) -> Result<()> {
    let brand_raw = fs::read_to_string(root.join("brand.toml"))?;
    let brand: toml::Value = brand_raw.parse()?;
    let app = brand["app"].as_table().context("brand.toml [app]")?;
    let name = app["name"].as_str().context("app.name")?;
    let cli_name = app["cli_name"].as_str().context("app.cli_name")?;
    let identifier = app["identifier"].as_str().context("app.identifier")?;

    let tauri_conf: serde_json::Value = serde_json::from_str(&fs::read_to_string(
        root.join("app/src-tauri/tauri.conf.json"),
    )?)?;
    if tauri_conf["productName"].as_str() != Some(name) {
        bail!(
            "tauri.conf.json productName ({:?}) != brand.toml ({name})",
            tauri_conf["productName"]
        );
    }
    if tauri_conf["identifier"].as_str() != Some(identifier) {
        bail!(
            "tauri.conf.json identifier ({:?}) != brand.toml ({identifier})",
            tauri_conf["identifier"]
        );
    }

    let cli_cargo: toml::Value = fs::read_to_string(root.join("crates/cli/Cargo.toml"))?.parse()?;
    let bin_name = cli_cargo["bin"][0]["name"].as_str().unwrap_or("");
    if bin_name != cli_name {
        bail!("crates/cli/Cargo.toml [[bin]].name ({bin_name}) != brand.toml ({cli_name})");
    }

    let ui_brand = fs::read_to_string(root.join("app/ui/src/brand.ts"))?;
    if !ui_brand.contains(name) || !ui_brand.contains(cli_name) {
        bail!("app/ui/src/brand.ts does not match brand.toml ({name} / {cli_name})");
    }

    println!("[brand] All manifests match brand.toml ({name} / {cli_name})");
    Ok(())
}

fn main() -> Result<()> {
    let cli = XtaskCli::parse();
    let root = repo_root();

    match cli.cmd {
        XtaskCmd::Eval {
            regenerate,
            update_baseline,
        } => {
            let corpus_dir = root.join("eval/generated");
            if regenerate || !corpus_dir.join("manifest.jsonl").exists() {
                println!(
                    "[eval] generating synthetic corpus in {}...",
                    corpus_dir.display()
                );
                let samples = generate_eval_corpus(&corpus_dir).map_err(anyhow::Error::msg)?;
                let degraded = samples.iter().filter(|s| s.degraded).count();
                println!(
                    "[eval] generated {} labelled files ({degraded} degraded = {:.1}%)",
                    samples.len(),
                    (degraded as f64 / samples.len().max(1) as f64) * 100.0
                );
            }

            let out = run_m1_eval(&corpus_dir).map_err(anyhow::Error::msg)?;
            println!("\n{}", out.metrics.format_table());
            println!(
                "Installed OCR packs : {:?}\nMissing OCR packs   : {:?}",
                out.available_ocr_languages, out.missing_target_ocr_languages
            );
            println!("\n--- Calibration Curve ---");
            for bin in &out.calibration_bins {
                println!(
                    "  [{}] n={:<3} avg_conf={:.3} empirical_acc={:.3}",
                    bin.bin_range, bin.count, bin.avg_confidence, bin.empirical_accuracy
                );
            }
            println!("\n--- Latency by Format ---");
            for lat in &out.latency_by_format {
                println!(
                    "  {:<15} n={:<3} p50={:>6.2} ms  p95={:>6.2} ms",
                    lat.format_kind, lat.count, lat.p50_ms, lat.p95_ms
                );
            }
            if !out.error_examples.is_empty() {
                println!("\n--- Sample Errors / False Auto ---");
                for ex in &out.error_examples {
                    println!("  {ex}");
                }
            }

            let baseline_path = root.join("eval/baseline.json");
            if update_baseline {
                if out.metrics.auto_file_precision.unwrap_or(0.0) < 0.98 {
                    bail!(
                        "Refusing to record baseline with auto-file precision < 98%: {:.2}%",
                        out.metrics.auto_file_precision.unwrap_or(0.0) * 100.0
                    );
                }
                write_baseline_json(&baseline_path, &out.metrics).map_err(anyhow::Error::msg)?;
                println!("\n[eval] updated {}", baseline_path.display());
            } else {
                out.metrics.check_against_baseline(&baseline_path)?;
            }
        }
        XtaskCmd::FetchPdfium { arch } => {
            fetch_pdfium(&root, &arch)?;
        }
        XtaskCmd::CheckPrivacy => {
            check_crate_tree_for_http("engine")?;
            check_crate_tree_for_http("worker")?;
        }
        XtaskCmd::CheckBrand => {
            check_brand(&root)?;
        }
        XtaskCmd::StageRelease { arch } => {
            stage_release(&root, &arch)?;
        }
    }

    Ok(())
}

fn stage_release(root: &Path, arch: &str) -> Result<()> {
    let release_dir = root.join("target/release");
    let out_dir = root.join("dist").join(format!("ClearFolio-{arch}"));
    if out_dir.exists() {
        fs::remove_dir_all(&out_dir)?;
    }
    fs::create_dir_all(&out_dir)?;

    let app_exe = release_dir.join("app.exe");
    let worker_exe = release_dir.join("worker.exe");
    let cli_exe = release_dir.join("clearfolio.exe");
    let pdfium_dll = root
        .join("third_party/pdfium")
        .join(arch)
        .join("bin/pdfium.dll");

    for (src, dest_rel) in [
        (&app_exe, "ClearFolio.exe"),
        (&worker_exe, "worker.exe"),
        (&cli_exe, "cli/clearfolio.exe"),
        (&pdfium_dll, "pdfium.dll"),
    ] {
        if !src.is_file() {
            bail!(
                "missing release artifact {}; build with `cargo build --release -p app -p worker -p cli` and `cargo xtask fetch-pdfium --arch {arch}` first",
                src.display()
            );
        }
        let dest = out_dir.join(dest_rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(src, dest)?;
    }

    for doc in ["README.md", "THIRD_PARTY_LICENSES.md"] {
        let p = root.join(doc);
        if p.is_file() {
            fs::copy(p, out_dir.join(doc))?;
        }
    }

    println!("[release] Staged portable bundle at {}", out_dir.display());
    Ok(())
}
