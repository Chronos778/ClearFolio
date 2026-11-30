fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    #[cfg(windows)]
    {
        let windows_attrs =
            tauri_build::WindowsAttributes::new().app_manifest(include_str!("app.manifest"));
        let attrs = tauri_build::Attributes::new().windows_attributes(windows_attrs);
        tauri_build::try_build(attrs).expect("failed to run tauri_build");
    }
    #[cfg(not(windows))]
    {
        tauri_build::build();
    }
}
