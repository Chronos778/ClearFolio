use std::env;
use std::fs;
use std::path::PathBuf;

fn escape_rust_str(s: &str) -> String {
    s.escape_default().to_string()
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let brand_path = manifest_dir.join("../../brand.toml");
    println!("cargo:rerun-if-changed={}", brand_path.display());

    let raw = fs::read_to_string(&brand_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", brand_path.display()));
    let value: toml::Value = raw
        .parse()
        .unwrap_or_else(|e| panic!("failed to parse {}: {e}", brand_path.display()));

    let app = value
        .get("app")
        .and_then(toml::Value::as_table)
        .expect("[app] section missing in brand.toml");
    let theme = value
        .get("theme")
        .and_then(toml::Value::as_table)
        .expect("[theme] section missing in brand.toml");

    let get_str = |tbl: &toml::map::Map<String, toml::Value>, key: &str| -> String {
        tbl.get(key)
            .and_then(toml::Value::as_str)
            .unwrap_or_else(|| panic!("missing string key '{key}' in brand.toml"))
            .to_string()
    };

    let generated = format!(
        "pub const APP_NAME: &str = \"{}\";\n\
         pub const CLI_NAME: &str = \"{}\";\n\
         pub const IDENTIFIER: &str = \"{}\";\n\
         pub const URI_SCHEME: &str = \"{}\";\n\
         pub const APPDATA_DIR: &str = \"{}\";\n\
         pub const VENDOR: &str = \"{}\";\n\
         pub const TAGLINE: &str = \"{}\";\n\
         pub const ACCENT_LIGHT: &str = \"{}\";\n\
         pub const ACCENT_DARK: &str = \"{}\";\n\
         pub const SURFACE_LIGHT: &str = \"{}\";\n\
         pub const SURFACE_DARK: &str = \"{}\";\n",
        escape_rust_str(&get_str(app, "name")),
        escape_rust_str(&get_str(app, "cli_name")),
        escape_rust_str(&get_str(app, "identifier")),
        escape_rust_str(&get_str(app, "uri_scheme")),
        escape_rust_str(&get_str(app, "appdata_dir")),
        escape_rust_str(&get_str(app, "vendor")),
        escape_rust_str(&get_str(app, "tagline")),
        escape_rust_str(&get_str(theme, "accent_light")),
        escape_rust_str(&get_str(theme, "accent_dark")),
        escape_rust_str(&get_str(theme, "surface_light")),
        escape_rust_str(&get_str(theme, "surface_dark")),
    );

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("brand_generated.rs"), generated)
        .expect("failed to write brand_generated.rs");
}
