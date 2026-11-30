use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
    FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_SYSTEM, GetDriveTypeW, GetFileAttributesW,
    INVALID_FILE_ATTRIBUTES, SetFileAttributesW,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::WindowsProgramming::{
    DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOTE, DRIVE_REMOVABLE,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, KF_FLAG_DONT_VERIFY,
    SHGetKnownFolderPath,
};
use windows::core::{GUID, PCWSTR};

use crate::classifier::ClassificationDecision;
use crate::error::{EngineError, EngineResult};
use crate::safety::{to_wide_null, to_win32_path_wide};
use crate::traits::DocType;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FolderMode {
    Off,
    Suggest,
    Auto,
}

impl FolderMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Suggest => "suggest",
            Self::Auto => "auto",
        }
    }

    pub fn parse(s: &str) -> EngineResult<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" => Ok(Self::Off),
            "suggest" => Ok(Self::Suggest),
            "auto" => Ok(Self::Auto),
            other => Err(EngineError::actionable(
                "E_INVALID_FOLDER_MODE",
                format!("Unsupported watched folder mode '{other}'."),
                "Folder mode must be one of: off, suggest, or auto.",
                "Select Off, Suggest, or Auto.",
            )),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchedFolder {
    pub id: i64,
    pub path: String,
    pub display_name: String,
    pub mode: FolderMode,
    pub include_subfolders: bool,
    pub allow_network_or_removable: bool,
    pub hydrate_cloud_placeholders: bool,
    pub first_run_completed: bool,
    pub destination_root: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnownFolderSuggestion {
    pub id: String,
    pub label: String,
    pub path: String,
    pub exists: bool,
    pub cloud_provider: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OriginKind {
    LocalFixed,
    MappedNetworkDrive,
    UncNetwork,
    WslPath,
    RemovableDrive,
    OpticalDrive,
    Unknown,
}

impl OriginKind {
    pub fn requires_opt_in(self) -> bool {
        !matches!(self, Self::LocalFixed)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LocalFixed => "Local drive",
            Self::MappedNetworkDrive => "Network drive",
            Self::UncNetwork => "UNC network share",
            Self::WslPath => "WSL filesystem",
            Self::RemovableDrive => "Removable drive",
            Self::OpticalDrive => "Optical drive",
            Self::Unknown => "Unknown volume type",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CloudPlaceholderInfo {
    pub raw_attributes: u32,
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum NeverTouchReason {
    ProtectedSystemLocation,
    SortedDestinationSubtree,
    DevProject(String),
    PortableAppFolder,
    HiddenOrSystemAttribute,
    ShellOrShortcutFile,
    TransientOrLockFile,
}

impl NeverTouchReason {
    pub fn description(&self) -> String {
        match self {
            Self::ProtectedSystemLocation => {
                "Inside Windows/Program Files or protected OS directory".to_string()
            }
            Self::SortedDestinationSubtree => {
                "Inside ClearFolio sorted destination directory".to_string()
            }
            Self::DevProject(marker) => {
                format!("Inside developer project directory ({marker})")
            }
            Self::PortableAppFolder => "Inside portable application folder".to_string(),
            Self::HiddenOrSystemAttribute => "File or parent folder is Hidden/System".to_string(),
            Self::ShellOrShortcutFile => {
                "Shell shortcut or OS metadata (.lnk/.url/desktop.ini)".to_string()
            }
            Self::TransientOrLockFile => {
                "Active browser download, temp, or editor lock file".to_string()
            }
        }
    }
}

fn query_known_folder(rfid: &GUID, fallback_leaf: &str) -> Option<PathBuf> {
    let sh_result = unsafe { SHGetKnownFolderPath(rfid, KF_FLAG_DONT_VERIFY, None) };
    if let Ok(ptr) = sh_result {
        unsafe {
            let mut len = 0usize;
            while *ptr.0.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr.0, len);
            let os = OsString::from_wide(slice);
            CoTaskMemFree(Some(ptr.0 as *const _));
            return Some(PathBuf::from(os));
        }
    }

    // Fallback for restricted/sandboxed tokens that block HKCU Shell Folder registry reads.
    if fallback_leaf != "Downloads"
        && let Ok(od) = std::env::var("OneDrive")
    {
        let candidate = PathBuf::from(od).join(fallback_leaf);
        if candidate.exists() {
            return Some(candidate);
        }
    }
    std::env::var_os("USERPROFILE").map(|profile| PathBuf::from(profile).join(fallback_leaf))
}

pub fn detect_cloud_provider(path: &Path) -> Option<String> {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    if lower.contains("\\onedrive") {
        return Some("OneDrive".to_string());
    }
    if lower.contains("\\dropbox") {
        return Some("Dropbox".to_string());
    }
    if lower.contains("\\google drive") || lower.contains("\\my drive") {
        return Some("Google Drive".to_string());
    }
    None
}

/// Discovers Downloads, Desktop, and Documents via `SHGetKnownFolderPath`, including OneDrive redirections.
pub fn discover_known_folders() -> Vec<KnownFolderSuggestion> {
    let specs: &[(&'static str, &'static str, &GUID)] = &[
        ("downloads", "Downloads", &FOLDERID_Downloads),
        ("desktop", "Desktop", &FOLDERID_Desktop),
        ("documents", "Documents", &FOLDERID_Documents),
    ];

    specs
        .iter()
        .filter_map(|(id, label, guid)| {
            let p = query_known_folder(guid, label)?;
            let exists = p.is_dir();
            let cloud_provider = detect_cloud_provider(&p);
            Some(KnownFolderSuggestion {
                id: (*id).to_string(),
                label: (*label).to_string(),
                path: p.display().to_string(),
                exists,
                cloud_provider,
            })
        })
        .collect()
}

/// Classifies whether a path lives on a local fixed drive, network/UNC/`\\wsl$`, or removable media.
pub fn classify_folder_origin(path: &Path) -> OriginKind {
    let raw = path.to_string_lossy();
    let norm = raw.replace('/', "\\");
    let stripped = norm.strip_prefix(r"\\?\").unwrap_or(&norm);
    let lower = stripped.to_ascii_lowercase();

    if lower.starts_with(r"\\wsl$\")
        || lower.starts_with(r"\\wsl.localhost\")
        || lower == r"\\wsl$"
        || lower == r"\\wsl.localhost"
    {
        return OriginKind::WslPath;
    }
    if lower.starts_with(r"\\") || norm.to_ascii_lowercase().starts_with(r"\\?\unc\") {
        return OriginKind::UncNetwork;
    }

    let root = if stripped.as_bytes().get(1) == Some(&b':') {
        format!(r"{}:\", &stripped[..1])
    } else {
        return OriginKind::Unknown;
    };

    let wide = to_wide_null(std::ffi::OsStr::new(&root));
    let dtype = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
    match dtype {
        DRIVE_FIXED | DRIVE_RAMDISK => OriginKind::LocalFixed,
        DRIVE_REMOTE => OriginKind::MappedNetworkDrive,
        DRIVE_REMOVABLE => OriginKind::RemovableDrive,
        DRIVE_CDROM => OriginKind::OpticalDrive,
        _ => OriginKind::Unknown,
    }
}

pub fn validate_watched_folder_candidate(
    path: &Path,
    allow_network_or_removable: bool,
) -> EngineResult<OriginKind> {
    if !path.is_absolute() {
        return Err(EngineError::InvalidPath {
            reason: format!(
                "Watched folder '{}' must be an absolute path.",
                path.display()
            ),
        });
    }
    if is_protected_system_path(path) {
        return Err(EngineError::actionable(
            "E_PROTECTED_FOLDER",
            format!("Cannot watch protected system folder '{}'.", path.display()),
            "Watching Windows, Program Files, or OS internals could destabilize system files.",
            "Choose a user folder such as Downloads, Desktop, Documents, or a dedicated project-free directory.",
        ));
    }
    if is_drive_root(path) {
        return Err(EngineError::actionable(
            "E_DRIVE_ROOT_FORBIDDEN",
            format!("Cannot watch entire drive root '{}'.", path.display()),
            "Watching a drive root risks scanning Windows, Program Files, and application data.",
            "Select a specific folder inside the drive instead.",
        ));
    }

    let origin = classify_folder_origin(path);
    if origin.requires_opt_in() && !allow_network_or_removable {
        return Err(EngineError::actionable(
            "E_NETWORK_OR_REMOVABLE_OPT_IN",
            format!(
                "{} '{}' is disabled by default.",
                origin.label(),
                path.display()
            ),
            "Network shares, UNC paths, \\\\wsl$, and removable drives are off unless explicitly opted in per folder.",
            "Enable 'Allow network / removable / WSL drive' for this folder if you intentionally want to sort it.",
        ));
    }

    if !path.is_dir() {
        return Err(EngineError::actionable(
            "E_FOLDER_MISSING",
            format!("Folder does not exist: '{}'.", path.display()),
            "The selected directory could not be found on disk.",
            "Create the folder or pick an existing directory.",
        ));
    }

    Ok(origin)
}

fn is_drive_root(path: &Path) -> bool {
    let raw = path.to_string_lossy().replace('/', "\\");
    let s = raw
        .strip_prefix(r"\\?\")
        .unwrap_or(&raw)
        .trim_end_matches('\\');
    s.len() == 2 && s.as_bytes().get(1) == Some(&b':')
}

pub fn get_win32_file_attributes(path: &Path) -> Option<u32> {
    let (_, wide) = to_win32_path_wide(path).ok()?;
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    if attrs == INVALID_FILE_ATTRIBUTES {
        None
    } else {
        Some(attrs)
    }
}

/// Test/diagnostic helper for toggling `FILE_ATTRIBUTE_OFFLINE` / `HIDDEN` / `SYSTEM` on Windows files.
pub fn set_win32_file_attributes(path: &Path, raw_attrs: u32) -> EngineResult<()> {
    let (_, wide) = to_win32_path_wide(path)?;
    unsafe {
        SetFileAttributesW(
            PCWSTR(wide.as_ptr()),
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(raw_attrs),
        )
    }
    .map_err(|e| EngineError::Io {
        context: format!("setting file attributes on {}", path.display()),
        source: std::io::Error::from_raw_os_error(e.code().0),
    })
}

/// Inspects Win32 file attributes WITHOUT opening a data handle so cloud placeholders are never hydrated.
pub fn inspect_cloud_placeholder(path: &Path) -> Option<CloudPlaceholderInfo> {
    let attrs = get_win32_file_attributes(path)?;
    let mut flags = Vec::new();
    if (attrs & FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0) != 0 {
        flags.push("RECALL_ON_DATA_ACCESS".to_string());
    }
    if (attrs & FILE_ATTRIBUTE_RECALL_ON_OPEN.0) != 0 {
        flags.push("RECALL_ON_OPEN".to_string());
    }
    if (attrs & FILE_ATTRIBUTE_OFFLINE.0) != 0 {
        flags.push("OFFLINE".to_string());
    }
    if flags.is_empty() {
        None
    } else {
        Some(CloudPlaceholderInfo {
            raw_attributes: attrs,
            flags,
        })
    }
}

pub fn is_protected_system_path(path: &Path) -> bool {
    let norm = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    let trimmed = norm.strip_prefix(r"\\?\").unwrap_or(&norm);

    const PROTECTED_SYSTEM_PREFIXES: &[&str] = &[
        r"\windows",
        r"\program files",
        r"\program files (x86)",
        r"\programdata",
        r"\$recycle.bin",
        r"\system volume information",
        r"\recovery",
    ];

    if let Some(after_drive) = trimmed.get(2..)
        && trimmed.as_bytes().get(1) == Some(&b':')
    {
        for prefix in PROTECTED_SYSTEM_PREFIXES {
            if after_drive == *prefix || after_drive.starts_with(&format!(r"{prefix}\")) {
                return true;
            }
        }
    }

    if let Ok(local_app) = crate::brand::local_app_data_dir() {
        let local_norm = local_app
            .to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase();
        let local_clean = local_norm.strip_prefix(r"\\?\").unwrap_or(&local_norm);
        if trimmed == local_clean || trimmed.starts_with(&format!(r"{local_clean}\")) {
            return true;
        }
    }

    false
}

pub fn default_sorted_root(folder: &WatchedFolder) -> PathBuf {
    match &folder.destination_root {
        Some(custom) if !custom.trim().is_empty() => PathBuf::from(custom),
        _ => PathBuf::from(&folder.path).join("Sorted"),
    }
}

const DEV_MARKERS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "package.json",
    "Cargo.toml",
    "pyproject.toml",
    "go.mod",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "CMakeLists.txt",
    "Gemfile",
    "composer.json",
    "mix.exs",
];

fn detect_dev_project_dir(dir: &Path) -> Option<String> {
    for marker in DEV_MARKERS {
        if dir.join(marker).exists() {
            return Some((*marker).to_string());
        }
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.ends_with(".sln")
            || name.ends_with(".csproj")
            || name.ends_with(".vbproj")
            || name.ends_with(".fsproj")
            || name.ends_with(".vcxproj")
        {
            return Some(entry.file_name().to_string_lossy().to_string());
        }
    }
    None
}

fn is_portable_app_dir(dir: &Path) -> bool {
    if dir.join(".portable").exists() || dir.join("portable.txt").exists() {
        return true;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    let mut exe_count = 0usize;
    let mut dll_count = 0usize;
    let mut has_pak_or_locales = false;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.ends_with(".exe") {
            exe_count += 1;
        } else if name.ends_with(".dll") {
            dll_count += 1;
        } else if name == "resources.pak" || name == "locales" {
            has_pak_or_locales = true;
        }
    }
    if exe_count == 0 {
        return false;
    }
    let dir_name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    dir_name.contains("portable") || dll_count >= 1 || has_pak_or_locales
}

pub fn is_transient_or_lock_filename(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    if lower.starts_with("~$") || lower.starts_with(".~lock.") {
        return true;
    }
    const TRANSIENT_EXTS: &[&str] = &[
        ".crdownload",
        ".part",
        ".partial",
        ".tmp",
        ".temp",
        ".download",
        ".opdownload",
        ".!qb",
        ".!ut",
        ".lck",
    ];
    TRANSIENT_EXTS.iter().any(|ext| lower.ends_with(ext))
}

pub fn is_shell_or_shortcut_filename(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "desktop.ini" | "thumbs.db" | ".ds_store" | "ehthumbs.db" | "iconcache.db"
    ) {
        return true;
    }
    const SHELL_EXTS: &[&str] = &[".lnk", ".url", ".pif", ".scf"];
    SHELL_EXTS.iter().any(|ext| lower.ends_with(ext))
}

fn normalize_cmp_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    stripped.trim_end_matches('\\').to_ascii_lowercase()
}

/// Checks every Section 4.6 rule before scanning or touching a file.
pub fn check_never_touch(
    watch_root: &Path,
    dest_root: &Path,
    path: &Path,
) -> Option<NeverTouchReason> {
    if is_protected_system_path(path) {
        return Some(NeverTouchReason::ProtectedSystemLocation);
    }

    let path_low = normalize_cmp_path(path);
    let dest_low = normalize_cmp_path(dest_root);
    if !dest_low.is_empty()
        && (path_low == dest_low || path_low.starts_with(&format!(r"{dest_low}\")))
    {
        return Some(NeverTouchReason::SortedDestinationSubtree);
    }

    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if is_transient_or_lock_filename(file_name) {
        return Some(NeverTouchReason::TransientOrLockFile);
    }
    if is_shell_or_shortcut_filename(file_name) {
        return Some(NeverTouchReason::ShellOrShortcutFile);
    }

    if let Some(attrs) = get_win32_file_attributes(path)
        && (attrs & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0)) != 0
    {
        return Some(NeverTouchReason::HiddenOrSystemAttribute);
    }

    let watch_canon = normalize_cmp_path(watch_root);
    let mut cur_dir = path.parent();
    while let Some(dir) = cur_dir {
        let dir_low = normalize_cmp_path(dir);
        let dir_name = dir.file_name().and_then(|s| s.to_str()).unwrap_or_default();

        if dir_low != watch_canon && dir_name.starts_with('.') {
            return Some(NeverTouchReason::HiddenOrSystemAttribute);
        }

        if let Some(marker) = detect_dev_project_dir(dir) {
            return Some(NeverTouchReason::DevProject(marker));
        }

        // Only protect nested subfolders as portable apps so installers in top-level Downloads still classify.
        if dir_low != watch_canon && is_portable_app_dir(dir) {
            return Some(NeverTouchReason::PortableAppFolder);
        }

        if dir_low == watch_canon || !dir_low.starts_with(&format!(r"{watch_canon}\")) {
            break;
        }
        cur_dir = dir.parent();
    }

    None
}

/// Checks whether a directory itself should be skipped during recursive traversal.
pub fn should_skip_directory(watch_root: &Path, dest_root: &Path, dir: &Path) -> bool {
    if is_protected_system_path(dir) {
        return true;
    }

    let dir_low = normalize_cmp_path(dir);
    let dest_low = normalize_cmp_path(dest_root);
    if !dest_low.is_empty()
        && (dir_low == dest_low || dir_low.starts_with(&format!(r"{dest_low}\")))
    {
        return true;
    }

    let watch_low = normalize_cmp_path(watch_root);
    if dir_low != watch_low {
        if let Some(name) = dir.file_name().and_then(|s| s.to_str())
            && (name.starts_with('.')
                || matches!(
                    name.to_ascii_lowercase().as_str(),
                    "node_modules" | "target" | "__pycache__" | ".venv" | "venv"
                ))
        {
            return true;
        }
        if let Some(attrs) = get_win32_file_attributes(dir)
            && (attrs & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0)) != 0
        {
            return true;
        }
        if detect_dev_project_dir(dir).is_some() || is_portable_app_dir(dir) {
            return true;
        }
    }
    false
}

/// Computes deterministic organized destination subfolder for a classified document.
pub fn compute_dest_dir(folder: &WatchedFolder, decision: &ClassificationDecision) -> PathBuf {
    let base = default_sorted_root(folder);
    let year = decision
        .fields
        .date_iso
        .as_deref()
        .and_then(|d| d.split('-').next())
        .filter(|y| y.len() == 4 && y.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or("Unsorted Year");

    match decision.doc_type {
        DocType::Invoice => base.join("Finance").join(year).join("Invoices"),
        DocType::Receipt => base.join("Finance").join(year).join("Receipts"),
        DocType::BankStatement => base.join("Finance").join(year).join("Statements"),
        DocType::Tax => base.join("Finance").join(year).join("Tax"),
        DocType::Payslip => base.join("Finance").join(year).join("Payslips"),
        DocType::Ticket => base.join("Travel").join(year).join("Tickets"),
        DocType::Booking => base.join("Travel").join(year).join("Bookings"),
        DocType::Contract => base.join("Documents").join("Contracts"),
        DocType::Resume => base.join("Documents").join("Resumes"),
        DocType::Id => base.join("Documents").join("Identity"),
        DocType::Paper => base.join("Library").join("Papers"),
        DocType::Notes => base.join("Library").join("Notes"),
        DocType::Screenshot => base.join("Media").join("Screenshots"),
        DocType::Photo => base.join("Media").join("Photos"),
        DocType::Recording => base.join("Media").join("Recordings"),
        DocType::Installer => base.join("Packages").join("Installers"),
        DocType::Archive => base.join("Packages").join("Archives"),
        DocType::Code => base.join("Packages").join("Code"),
        DocType::Other => base.join("General"),
    }
}
