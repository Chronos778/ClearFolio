use std::path::{Component, Path, PathBuf};

use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};

use crate::error::{EngineError, EngineResult};
use crate::traits::FileOps;

pub const MAX_COMPONENT_UTF16: usize = 255;

const RESERVED_STEMS: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_forbidden_char(c: char) -> bool {
    matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control()
}

/// Counts UTF-16 code units, matching NTFS / Win32 component limits.
pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn truncate_to_utf16(s: &str, max_units: usize) -> &str {
    let mut units = 0usize;
    let mut end_byte = 0usize;
    for (idx, ch) in s.char_indices() {
        let len16 = ch.len_utf16();
        if units + len16 > max_units {
            break;
        }
        units += len16;
        end_byte = idx + ch.len_utf8();
    }
    &s[..end_byte]
}

/// Checks whether the first dot-separated stem (ignoring trailing spaces) is a Windows reserved device name.
pub fn is_reserved_device_name(component: &str) -> bool {
    let first_seg = component
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ');
    let upper = first_seg.to_ascii_uppercase();
    if RESERVED_STEMS.contains(&upper.as_str()) {
        return true;
    }
    // Windows CreateFileW also treats COM¹/²/³ and LPT¹/²/³ specially in some path parsers.
    matches!(
        upper.as_str(),
        "COM\u{00B9}"
            | "COM\u{00B2}"
            | "COM\u{00B3}"
            | "LPT\u{00B9}"
            | "LPT\u{00B2}"
            | "LPT\u{00B3}"
    )
}

fn split_stem_ext(name: &str) -> (&str, &str) {
    if let Some(dot) = name.rfind('.')
        && dot > 0
    {
        let ext = &name[dot..];
        if utf16_len(ext) <= 32 {
            return (&name[..dot], ext);
        }
    }
    (name, "")
}

fn ensure_nfc(s: &str) -> String {
    match is_nfc_quick(s.chars()) {
        IsNormalized::Yes => s.to_owned(),
        _ => s.nfc().collect(),
    }
}

fn clean_trailing_and_reserved(candidate: String) -> String {
    let trimmed = candidate.trim_end_matches(['.', ' ']).to_owned();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return "untitled".to_string();
    }
    if is_reserved_device_name(&trimmed) {
        let prefixed = format!("_{trimmed}");
        if utf16_len(&prefixed) > MAX_COMPONENT_UTF16 {
            // Keep extension if present while staying within 255 UTF-16 units.
            let (stem, ext) = split_stem_ext(&prefixed);
            let budget = MAX_COMPONENT_UTF16.saturating_sub(utf16_len(ext));
            let cut_stem = truncate_to_utf16(stem, budget).trim_end_matches(['.', ' ']);
            return if cut_stem.is_empty() {
                format!("_file{ext}")
            } else {
                format!("{cut_stem}{ext}")
            };
        }
        return prefixed;
    }
    trimmed
}

/// Sanitises a single filename (or folder component) to be safe on NTFS/Win32.
///
/// Guarantees:
/// - NFC-normalised
/// - `<>:"/\|?*` and control characters replaced with `_`
/// - Trailing dots and spaces removed; never empty, `.` or `..`
/// - Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1-9`, `LPT1-9`) prefixed
/// - At most 255 UTF-16 code units, preserving a short extension where possible
pub fn sanitise_component(raw: &str) -> String {
    let nfc = ensure_nfc(raw);
    let mut replaced = String::with_capacity(nfc.len());
    for ch in nfc.chars() {
        if is_forbidden_char(ch) {
            replaced.push('_');
        } else {
            replaced.push(ch);
        }
    }

    let cleaned = clean_trailing_and_reserved(replaced);
    if utf16_len(&cleaned) <= MAX_COMPONENT_UTF16 {
        return ensure_nfc(&cleaned);
    }

    let (stem, ext) = split_stem_ext(&cleaned);
    let ext_len = utf16_len(ext);
    let result = if !ext.is_empty() && ext_len < MAX_COMPONENT_UTF16 {
        let stem_budget = MAX_COMPONENT_UTF16 - ext_len;
        let truncated_stem = truncate_to_utf16(stem, stem_budget).trim_end_matches(['.', ' ']);
        let combined = if truncated_stem.is_empty() {
            format!("untitled{ext}")
        } else {
            format!("{truncated_stem}{ext}")
        };
        clean_trailing_and_reserved(combined)
    } else {
        let truncated = truncate_to_utf16(&cleaned, MAX_COMPONENT_UTF16).to_owned();
        clean_trailing_and_reserved(truncated)
    };

    ensure_nfc(&result)
}

/// Formats a collision-suffixed filename (`"stem (2).ext"`) without exceeding 255 UTF-16 units.
pub fn with_collision_suffix(sanitised_name: &str, index: u32) -> String {
    let base = sanitise_component(sanitised_name);
    let suffix = format!(" ({index})");
    let suffix_len = utf16_len(&suffix);
    let (stem, ext) = split_stem_ext(&base);
    let ext_len = utf16_len(ext);

    let budget = MAX_COMPONENT_UTF16
        .saturating_sub(suffix_len)
        .saturating_sub(ext_len);
    let truncated_stem = truncate_to_utf16(stem, budget).trim_end_matches(['.', ' ']);
    let combined = if truncated_stem.is_empty() {
        format!("untitled{suffix}{ext}")
    } else {
        format!("{truncated_stem}{suffix}{ext}")
    };
    sanitise_component(&combined)
}

/// Finds a destination path in `dir` that never collides case-insensitively with an existing file.
pub fn resolve_non_colliding_path(
    dir: &Path,
    desired_name: &str,
    fs: &dyn FileOps,
) -> EngineResult<PathBuf> {
    let base = sanitise_component(desired_name);
    let first = dir.join(&base);
    if !fs.exists_case_insensitive(&first)? {
        return Ok(first);
    }

    for idx in 2..=10_000u32 {
        let candidate_name = with_collision_suffix(&base, idx);
        let candidate_path = dir.join(&candidate_name);
        if !fs.exists_case_insensitive(&candidate_path)? {
            return Ok(candidate_path);
        }
    }

    Err(EngineError::actionable(
        "E_COLLISION_EXHAUSTED",
        format!("Too many similarly named files in '{}'.", dir.display()),
        format!("Over 10,000 existing collisions found for '{base}'."),
        "Move or archive older duplicate files in the destination folder and retry.",
    ))
}

/// Converts an absolute Windows path to extended-length `\\?\` syntax when helpful or long.
///
/// Relative paths are resolved first if needed by the caller; if already `\\?\`, returns normalized separators.
pub fn to_extended_length_path(path: &Path) -> EngineResult<PathBuf> {
    let raw = path.to_string_lossy();
    if raw.is_empty() {
        return Err(EngineError::InvalidPath {
            reason: "Path cannot be empty.".to_string(),
        });
    }

    if raw.starts_with(r"\\?\") {
        return Ok(PathBuf::from(raw.replace('/', "\\")));
    }

    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| EngineError::Io {
                context: "resolving current directory".to_string(),
                source: e,
            })?
            .join(path)
    };

    // Normalize `.` and `..` lexically because `\\?\` disables Win32 dot-segment normalization.
    let mut normalized = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }

    let s = normalized.to_string_lossy().replace('/', "\\");
    if let Some(unc_tail) = s.strip_prefix(r"\\") {
        if unc_tail.starts_with(r"?\") {
            Ok(PathBuf::from(s))
        } else {
            Ok(PathBuf::from(format!(r"\\?\UNC\{unc_tail}")))
        }
    } else {
        Ok(PathBuf::from(format!(r"\\?\{s}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn handles_reserved_names_and_extensions() {
        assert_eq!(sanitise_component("CON"), "_CON");
        assert_eq!(sanitise_component("con.txt"), "_con.txt");
        assert_eq!(sanitise_component("NUL .pdf"), "_NUL .pdf");
        assert_eq!(sanitise_component("COM1.tar.gz"), "_COM1.tar.gz");
        assert_eq!(sanitise_component("lpt9"), "_lpt9");
        assert_eq!(sanitise_component("CONSOLE.pdf"), "CONSOLE.pdf");
    }

    #[test]
    fn handles_invalid_chars_trailing_dots_and_empty() {
        assert_eq!(
            sanitise_component("a<b>c:d/e\\f|g?h*i"),
            "a_b_c_d_e_f_g_h_i"
        );
        assert_eq!(sanitise_component("invoice.pdf. . ."), "invoice.pdf");
        assert_eq!(sanitise_component("...   "), "untitled");
        assert_eq!(sanitise_component(".."), "untitled");
        assert_eq!(sanitise_component(""), "untitled");
        assert_eq!(sanitise_component("a\x00b\x1fc\x7fd"), "a_b_c_d");
    }

    #[test]
    fn preserves_nfc_and_utf16_limits_with_surrogates() {
        // NFD "Cafe\u{0301}" -> NFC "Café"
        assert_eq!(sanitise_component("Cafe\u{0301}.pdf"), "Caf\u{00E9}.pdf");

        // 140 emoji (280 UTF-16 units) + ".pdf" (4 units) must stay <= 255 UTF-16 units and valid UTF-8.
        let emojis: String = std::iter::repeat_n('🧾', 140).collect();
        let long_name = format!("{emojis}.pdf");
        let out = sanitise_component(&long_name);
        assert!(utf16_len(&out) <= MAX_COMPONENT_UTF16);
        assert!(out.ends_with(".pdf"));

        let suffixed = with_collision_suffix(&out, 2);
        assert!(utf16_len(&suffixed) <= MAX_COMPONENT_UTF16);
        assert!(suffixed.ends_with(" (2).pdf"));
    }

    proptest! {
        #[test]
        fn prop_sanitised_component_satisfies_ntfs_invariants(raw in "\\PC{0,600}") {
            let out = sanitise_component(&raw);
            prop_assert!(!out.is_empty());
            prop_assert_ne!(out.as_str(), ".");
            prop_assert_ne!(out.as_str(), "..");
            prop_assert!(utf16_len(&out) <= MAX_COMPONENT_UTF16);
            prop_assert!(!out.ends_with('.'));
            prop_assert!(!out.ends_with(' '));
            prop_assert!(!is_reserved_device_name(&out));
            prop_assert!(!out.chars().any(is_forbidden_char));
            prop_assert_eq!(out.nfc().collect::<String>(), out.clone());

            let suffixed = with_collision_suffix(&out, 2);
            prop_assert!(utf16_len(&suffixed) <= MAX_COMPONENT_UTF16);
            prop_assert!(!is_reserved_device_name(&suffixed));
            prop_assert!(!suffixed.chars().any(is_forbidden_char));
            prop_assert!(!suffixed.ends_with('.'));
            prop_assert!(!suffixed.ends_with(' '));
        }
    }
}
