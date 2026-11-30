use serde::{Deserialize, Serialize};
use thiserror::Error;

pub type EngineResult<T> = Result<T, EngineError>;

/// Structured error payload designed for UI display: never "Something went wrong".
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionableDetail {
    pub code: String,
    pub what: String,
    pub why: String,
    pub fix: String,
}

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("{detail}")]
    Actionable { detail: ActionableDetail },

    #[error("Database error ({context}): {source}")]
    Database {
        context: &'static str,
        #[source]
        source: rusqlite::Error,
    },

    #[error("I/O error ({context}): {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    #[error("Controlled Folder Access blocked write to '{path}': {why}")]
    ControlledFolderAccess { path: String, why: String },

    #[error("File modified or moved externally at '{path}': {reason}")]
    ExternalModification { path: String, reason: String },

    #[error("Invalid path or filename: {reason}")]
    InvalidPath { reason: String },
}

impl std::fmt::Display for ActionableDetail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{}] {} Why: {} Fix: {}",
            self.code, self.what, self.why, self.fix
        )
    }
}

impl EngineError {
    pub fn actionable(
        code: impl Into<String>,
        what: impl Into<String>,
        why: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self::Actionable {
            detail: ActionableDetail {
                code: code.into(),
                what: what.into(),
                why: why.into(),
                fix: fix.into(),
            },
        }
    }

    /// Converts any engine error into a structured `what / why / fix` payload for UI/CLI output.
    pub fn to_actionable(&self) -> ActionableDetail {
        match self {
            Self::Actionable { detail } => detail.clone(),
            Self::Database { context, source } => ActionableDetail {
                code: "E_DATABASE".to_string(),
                what: format!("Local index operation failed during {context}."),
                why: source.to_string(),
                fix: "Close any other process locking index.db and retry; if corruption persists, restore from backup or reset the local index.".to_string(),
            },
            Self::Io { context, source } => ActionableDetail {
                code: "E_IO".to_string(),
                what: format!("File operation failed ({context})."),
                why: source.to_string(),
                fix: "Check file permissions, disk space, and whether another program has the file open.".to_string(),
            },
            Self::ControlledFolderAccess { path, why } => ActionableDetail {
                code: "E_CONTROLLED_FOLDER_ACCESS".to_string(),
                what: format!("Windows blocked modifying '{path}'."),
                why: why.clone(),
                fix: "Open Windows Security -> Virus & threat protection -> Ransomware protection -> Allow an app through Controlled folder access, and allow this app.".to_string(),
            },
            Self::ExternalModification { path, reason } => ActionableDetail {
                code: "E_EXTERNAL_MODIFICATION".to_string(),
                what: format!("Cannot safely revert '{path}'."),
                why: reason.clone(),
                fix: "Locate the moved or edited file manually; ClearFolio never overwrites externally changed files.".to_string(),
            },
            Self::InvalidPath { reason } => ActionableDetail {
                code: "E_INVALID_PATH".to_string(),
                what: "The target path or filename is not valid on Windows.".to_string(),
                why: reason.clone(),
                fix: "Choose an absolute path inside an enabled local folder and ensure the filename is not empty.".to_string(),
            },
        }
    }
}
