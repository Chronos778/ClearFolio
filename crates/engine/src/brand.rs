use std::path::PathBuf;

use crate::error::{EngineError, EngineResult};

include!(concat!(env!("OUT_DIR"), "/brand_generated.rs"));

/// Resolves the per-user local data directory (`%LOCALAPPDATA%\<APPDATA_DIR>`).
pub fn local_app_data_dir() -> EngineResult<PathBuf> {
    #[cfg(windows)]
    {
        if let Ok(path) = crate::safety::known_local_app_data() {
            return Ok(path.join(APPDATA_DIR));
        }
    }

    if let Ok(base) = std::env::var("LOCALAPPDATA")
        && !base.trim().is_empty()
    {
        return Ok(PathBuf::from(base).join(APPDATA_DIR));
    }

    Err(EngineError::actionable(
        "E_APPDATA_MISSING",
        "Could not locate the Windows local application data folder.",
        "Neither SHGetKnownFolderPath(FOLDERID_LocalAppData) nor LOCALAPPDATA returned a path.",
        "Ensure the LOCALAPPDATA environment variable is set or run inside a standard Windows user session.",
    ))
}

/// Resolves the default SQLite database file path.
pub fn default_db_path() -> EngineResult<PathBuf> {
    Ok(local_app_data_dir()?.join("index.db"))
}
