use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_HANDLE_EOF, FILETIME, HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CREATE_ALWAYS, CREATE_NEW, CreateFileW, DeleteFileW,
    FILE_ATTRIBUTE_NORMAL, FILE_FLAG_BACKUP_SEMANTICS, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    FILE_ID_INFO, FILE_SHARE_DELETE, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_ATTRIBUTES, FileIdInfo, FindClose, FindFirstStreamW, FindNextStreamW,
    FindStreamInfoStandard, FlushFileBuffers, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetFileTime, GetVolumeNameForVolumeMountPointW,
    GetVolumePathNameW, MOVEFILE_WRITE_THROUGH, MoveFileExW, OPEN_EXISTING, SetFileTime,
    WIN32_FIND_STREAM_DATA,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath};
use windows::core::PCWSTR;

use crate::error::{EngineError, EngineResult};
use crate::sanitiser::to_extended_length_path;
use crate::traits::{AlternateStream, FileOps, FileSnapshot};

pub fn known_local_app_data() -> EngineResult<PathBuf> {
    unsafe {
        let ptr = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KNOWN_FOLDER_FLAG(0), None)
            .map_err(|e| {
                EngineError::actionable(
                    "E_KNOWN_FOLDER",
                    "Could not query Windows LocalAppData folder.",
                    e.to_string(),
                    "Verify your Windows user profile folders are intact.",
                )
            })?;
        let mut len = 0usize;
        while *ptr.0.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr.0, len);
        let os = OsString::from_wide(slice);
        CoTaskMemFree(Some(ptr.0 as *const _));
        Ok(PathBuf::from(os))
    }
}

pub(crate) fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

pub(crate) fn to_win32_path_wide(path: &Path) -> EngineResult<(PathBuf, Vec<u16>)> {
    let ext = to_extended_length_path(path)?;
    let wide = to_wide_null(ext.as_os_str());
    Ok((ext, wide))
}

pub(crate) fn filetime_to_ns(ft: FILETIME) -> i64 {
    let ticks = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    // Windows FILETIME epoch is 1601-01-01; 1 tick = 100 ns. Store signed 100ns*100 safely relative to Unix epoch.
    const WINDOWS_TO_UNIX_EPOCH_100NS: i128 = 116_444_736_000_000_000;
    ((ticks as i128 - WINDOWS_TO_UNIX_EPOCH_100NS) * 100) as i64
}

pub(crate) struct OwnedHandle(pub(crate) HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub(crate) fn open_handle_read_attrs(wide: &[u16]) -> EngineResult<OwnedHandle> {
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            0, // Query attributes without reading data; avoids sharing locks where possible
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }
    .map_err(|e| EngineError::Io {
        context: "opening handle for file metadata".to_string(),
        source: std::io::Error::from_raw_os_error(e.code().0),
    })?;
    Ok(OwnedHandle(handle))
}

fn classify_win32_write_error(err: std::io::Error, path: &Path, context: &str) -> EngineError {
    if err.raw_os_error() == Some(ERROR_ACCESS_DENIED.0 as i32) {
        let lower = path.to_string_lossy().to_ascii_lowercase();
        if lower.contains("\\documents")
            || lower.contains("\\desktop")
            || lower.contains("\\pictures")
            || lower.contains("\\videos")
            || lower.contains("\\music")
        {
            return EngineError::ControlledFolderAccess {
                path: path.display().to_string(),
                why: err.to_string(),
            };
        }
    }
    EngineError::Io {
        context: format!("{context}: {}", path.display()),
        source: err,
    }
}

fn volume_root_for(path: &Path) -> EngineResult<String> {
    let probe = if path.exists() {
        path.to_path_buf()
    } else {
        let mut cur = path.parent();
        loop {
            match cur {
                Some(p) if p.exists() => break p.to_path_buf(),
                Some(p) => cur = p.parent(),
                None => break path.to_path_buf(),
            }
        }
    };

    let (_, wide) = to_win32_path_wide(&probe)?;
    let mut mount_buf = vec![0u16; 1024];
    unsafe {
        GetVolumePathNameW(PCWSTR(wide.as_ptr()), &mut mount_buf).map_err(|e| EngineError::Io {
            context: format!("querying volume mount path for {}", probe.display()),
            source: std::io::Error::from_raw_os_error(e.code().0),
        })?;
    }

    let mut vol_guid = vec![0u16; 260];
    let guid_res =
        unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(mount_buf.as_ptr()), &mut vol_guid) };
    if guid_res.is_ok() {
        let end = vol_guid
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(vol_guid.len());
        return Ok(String::from_utf16_lossy(&vol_guid[..end]).to_ascii_lowercase());
    }

    let end = mount_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(mount_buf.len());
    Ok(String::from_utf16_lossy(&mount_buf[..end]).to_ascii_lowercase())
}

/// Writes a named NTFS Alternate Data Stream (e.g. `:Zone.Identifier:$DATA`) to an existing file.
pub fn write_ads_stream(path: &Path, stream_name: &str, data: &[u8]) -> EngineResult<()> {
    let (ext, _) = to_win32_path_wide(path)?;
    let normalized_stream = if stream_name.starts_with(':') {
        stream_name.to_string()
    } else {
        format!(":{stream_name}:$DATA")
    };
    let full = format!("{}{}", ext.to_string_lossy(), normalized_stream);
    let full_w = to_wide_null(OsStr::new(&full));

    let handle = unsafe {
        CreateFileW(
            PCWSTR(full_w.as_ptr()),
            FILE_GENERIC_WRITE.0,
            FILE_SHARE_READ,
            None,
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .map_err(|e| EngineError::Io {
        context: format!("writing NTFS ADS {normalized_stream} on {}", path.display()),
        source: std::io::Error::from_raw_os_error(e.code().0),
    })?;
    let _owned = OwnedHandle(handle);

    let mut written = 0u32;
    let ok = unsafe {
        windows::Win32::Storage::FileSystem::WriteFile(handle, Some(data), Some(&mut written), None)
    };
    ok.map_err(|e| EngineError::Io {
        context: format!("writing bytes to NTFS ADS {normalized_stream}"),
        source: std::io::Error::from_raw_os_error(e.code().0),
    })?;
    Ok(())
}

/// Production Windows filesystem implementation enforcing non-destructive moves, ADS & timestamp preservation.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32FileOps;

impl Win32FileOps {
    fn copy_default_data_and_hash(src_ext: &Path, dst_ext: &Path) -> EngineResult<String> {
        let mut src_file = File::open(src_ext).map_err(|e| EngineError::Io {
            context: format!("opening source file {}", src_ext.display()),
            source: e,
        })?;

        let dst_w = to_wide_null(dst_ext.as_os_str());
        let dst_handle = unsafe {
            CreateFileW(
                PCWSTR(dst_w.as_ptr()),
                FILE_GENERIC_WRITE.0,
                FILE_SHARE_MODE(0),
                None,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .map_err(|e| {
            classify_win32_write_error(
                std::io::Error::from_raw_os_error(e.code().0),
                dst_ext,
                "creating destination file exclusively",
            )
        })?;
        let _owned_dst = OwnedHandle(dst_handle);

        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = src_file.read(&mut buf).map_err(|e| EngineError::Io {
                context: format!("reading source file {}", src_ext.display()),
                source: e,
            })?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            let mut offset = 0usize;
            while offset < n {
                let mut written = 0u32;
                unsafe {
                    windows::Win32::Storage::FileSystem::WriteFile(
                        dst_handle,
                        Some(&buf[offset..n]),
                        Some(&mut written),
                        None,
                    )
                }
                .map_err(|e| EngineError::Io {
                    context: format!("writing destination file {}", dst_ext.display()),
                    source: std::io::Error::from_raw_os_error(e.code().0),
                })?;
                offset += written as usize;
            }
        }

        unsafe {
            FlushFileBuffers(dst_handle).map_err(|e| EngineError::Io {
                context: format!("flushing {}", dst_ext.display()),
                source: std::io::Error::from_raw_os_error(e.code().0),
            })?;
        }

        Ok(hasher.finalize().to_hex().to_string())
    }

    fn read_times(src_ext: &Path) -> EngineResult<(FILETIME, FILETIME, FILETIME)> {
        let src_w = to_wide_null(src_ext.as_os_str());
        let handle = open_handle_read_attrs(&src_w)?;
        let mut created = FILETIME::default();
        let mut accessed = FILETIME::default();
        let mut written = FILETIME::default();
        unsafe {
            GetFileTime(
                handle.0,
                Some(&mut created),
                Some(&mut accessed),
                Some(&mut written),
            )
        }
        .map_err(|e| EngineError::Io {
            context: format!("reading timestamps on {}", src_ext.display()),
            source: std::io::Error::from_raw_os_error(e.code().0),
        })?;
        Ok((created, accessed, written))
    }

    fn write_times(dst_ext: &Path, times: (FILETIME, FILETIME, FILETIME)) -> EngineResult<()> {
        let dst_w = to_wide_null(dst_ext.as_os_str());
        let handle = unsafe {
            CreateFileW(
                PCWSTR(dst_w.as_ptr()),
                FILE_WRITE_ATTRIBUTES.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .map_err(|e| EngineError::Io {
            context: format!("opening {} to restore timestamps", dst_ext.display()),
            source: std::io::Error::from_raw_os_error(e.code().0),
        })?;
        let _owned = OwnedHandle(handle);

        unsafe { SetFileTime(handle, Some(&times.0), Some(&times.1), Some(&times.2)) }.map_err(
            |e| EngineError::Io {
                context: format!("setting timestamps on {}", dst_ext.display()),
                source: std::io::Error::from_raw_os_error(e.code().0),
            },
        )?;
        Ok(())
    }
}

impl FileOps for Win32FileOps {
    fn snapshot(&self, path: &Path) -> EngineResult<FileSnapshot> {
        let (ext, wide) = to_win32_path_wide(path)?;
        let handle = open_handle_read_attrs(&wide)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(handle.0, &mut info) }.map_err(|e| {
            EngineError::Io {
                context: format!("querying Win32 file info on {}", path.display()),
                source: std::io::Error::from_raw_os_error(e.code().0),
            }
        })?;
        let size_bytes = ((info.nFileSizeHigh as u64) << 32) | (info.nFileSizeLow as u64);
        let file_id_low = ((info.nFileIndexHigh as u64) << 32) | (info.nFileIndexLow as u64);
        let mtime_ns = filetime_to_ns(info.ftLastWriteTime);
        drop(handle);

        let blake3 = self.blake3_file(&ext)?;
        Ok(FileSnapshot {
            path: path.to_path_buf(),
            size_bytes,
            mtime_ns,
            blake3,
            volume_serial: info.dwVolumeSerialNumber,
            file_id_high: 0,
            file_id_low,
        })
    }

    fn blake3_file(&self, path: &Path) -> EngineResult<String> {
        let (ext, _) = to_win32_path_wide(path)?;
        let mut file = File::open(&ext).map_err(|e| EngineError::Io {
            context: format!("opening {} for blake3 hashing", path.display()),
            source: e,
        })?;
        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = file.read(&mut buf).map_err(|e| EngineError::Io {
                context: format!("reading {} for blake3 hashing", path.display()),
                source: e,
            })?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(hasher.finalize().to_hex().to_string())
    }

    fn same_volume(&self, src: &Path, dst: &Path) -> EngineResult<bool> {
        let src_vol = volume_root_for(src)?;
        let dst_vol = volume_root_for(dst)?;
        Ok(src_vol == dst_vol)
    }

    fn move_same_volume(&self, src: &Path, dst: &Path) -> EngineResult<()> {
        if self.exists_case_insensitive(dst)? {
            return Err(EngineError::actionable(
                "E_COLLISION",
                format!("Destination already exists: '{}'.", dst.display()),
                "ClearFolio never overwrites an existing file.",
                "Resolve the destination filename collision before retrying.",
            ));
        }
        if let Some(parent) = dst.parent() {
            self.ensure_dir_all(parent)?;
        }
        let (_, src_w) = to_win32_path_wide(src)?;
        let (_, dst_w) = to_win32_path_wide(dst)?;

        // Intentionally omit MOVEFILE_REPLACE_EXISTING and MOVEFILE_COPY_ALLOWED.
        unsafe {
            MoveFileExW(
                PCWSTR(src_w.as_ptr()),
                PCWSTR(dst_w.as_ptr()),
                MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(|e| {
            classify_win32_write_error(
                std::io::Error::from_raw_os_error(e.code().0),
                dst,
                "moving file on same volume",
            )
        })
    }

    fn copy_preserving_metadata(&self, src: &Path, dst: &Path) -> EngineResult<String> {
        if self.exists_case_insensitive(dst)? {
            return Err(EngineError::actionable(
                "E_COLLISION",
                format!("Destination already exists: '{}'.", dst.display()),
                "ClearFolio never overwrites an existing file.",
                "Resolve the destination filename collision before retrying.",
            ));
        }
        if let Some(parent) = dst.parent() {
            self.ensure_dir_all(parent)?;
        }

        let (src_ext, _) = to_win32_path_wide(src)?;
        let (dst_ext, _) = to_win32_path_wide(dst)?;

        let times = Self::read_times(&src_ext)?;
        let streams = self.read_ads_streams(&src_ext)?;
        let src_hash = Self::copy_default_data_and_hash(&src_ext, &dst_ext)?;

        // Copy all named NTFS alternate data streams (including Zone.Identifier / Mark of the Web).
        for stream in streams {
            write_ads_stream(&dst_ext, &stream.name, &stream.data)?;
        }

        // Restore timestamps last so stream/data writes do not advance LastWriteTime.
        Self::write_times(&dst_ext, times)?;

        // Re-open and verify BLAKE3 digest parity from disk.
        let dst_hash = self.blake3_file(&dst_ext)?;
        if dst_hash != src_hash {
            let _ = self.remove_file(&dst_ext);
            return Err(EngineError::actionable(
                "E_HASH_MISMATCH",
                format!(
                    "Copied file failed integrity verification at '{}'.",
                    dst.display()
                ),
                format!("Expected BLAKE3 {src_hash}, observed {dst_hash}."),
                "Check target drive health and available disk space, then retry.",
            ));
        }

        Ok(dst_hash)
    }

    fn remove_file(&self, path: &Path) -> EngineResult<()> {
        let (_, wide) = to_win32_path_wide(path)?;
        unsafe { DeleteFileW(PCWSTR(wide.as_ptr())) }.map_err(|e| EngineError::Io {
            context: format!("deleting {}", path.display()),
            source: std::io::Error::from_raw_os_error(e.code().0),
        })
    }

    fn ensure_dir_all(&self, dir: &Path) -> EngineResult<()> {
        let (ext, _) = to_win32_path_wide(dir)?;
        std::fs::create_dir_all(&ext)
            .map_err(|e| classify_win32_write_error(e, dir, "creating directory"))
    }

    fn exists_case_insensitive(&self, path: &Path) -> EngineResult<bool> {
        let (ext, _) = to_win32_path_wide(path)?;
        if ext.exists() {
            return Ok(true);
        }
        let Some(parent) = path.parent() else {
            return Ok(false);
        };
        let Some(target_name) = path.file_name().and_then(|s| s.to_str()) else {
            return Ok(false);
        };
        let (parent_ext, _) = to_win32_path_wide(parent)?;
        if !parent_ext.exists() {
            return Ok(false);
        }
        let target_lower = target_name.to_lowercase();
        let entries = std::fs::read_dir(&parent_ext).map_err(|e| EngineError::Io {
            context: format!("scanning directory {} for collisions", parent.display()),
            source: e,
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| EngineError::Io {
                context: format!("reading directory entry in {}", parent.display()),
                source: e,
            })?;
            if let Some(name) = entry.file_name().to_str()
                && name.to_lowercase() == target_lower
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn read_ads_streams(&self, path: &Path) -> EngineResult<Vec<AlternateStream>> {
        let (ext, wide) = to_win32_path_wide(path)?;
        let mut find_data = WIN32_FIND_STREAM_DATA::default();
        let find_handle = unsafe {
            FindFirstStreamW(
                PCWSTR(wide.as_ptr()),
                FindStreamInfoStandard,
                (&mut find_data as *mut WIN32_FIND_STREAM_DATA).cast(),
                Some(0),
            )
        };

        let find_handle = match find_handle {
            Ok(h) if h != INVALID_HANDLE_VALUE => h,
            Ok(_) => return Ok(Vec::new()),
            Err(_) => return Ok(Vec::new()),
        };

        struct StreamSearchGuard(HANDLE);
        impl Drop for StreamSearchGuard {
            fn drop(&mut self) {
                unsafe {
                    let _ = FindClose(self.0);
                }
            }
        }
        let _guard = StreamSearchGuard(find_handle);

        let mut streams = Vec::new();
        loop {
            let end = find_data
                .cStreamName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(find_data.cStreamName.len());
            let stream_name = String::from_utf16_lossy(&find_data.cStreamName[..end]);

            // Skip default unnamed file payload stream `::$DATA`.
            if !stream_name.is_empty() && stream_name != "::$DATA" {
                let full = format!("{}{}", ext.to_string_lossy(), stream_name);
                let full_w = to_wide_null(OsStr::new(&full));
                let stream_handle = unsafe {
                    CreateFileW(
                        PCWSTR(full_w.as_ptr()),
                        FILE_GENERIC_READ.0,
                        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                        None,
                        OPEN_EXISTING,
                        FILE_ATTRIBUTE_NORMAL,
                        None,
                    )
                };
                if let Ok(sh) = stream_handle {
                    let _owned_sh = OwnedHandle(sh);
                    let mut data = Vec::new();
                    let mut buf = [0u8; 4096];
                    loop {
                        let mut read_bytes = 0u32;
                        let r = unsafe {
                            windows::Win32::Storage::FileSystem::ReadFile(
                                sh,
                                Some(&mut buf),
                                Some(&mut read_bytes),
                                None,
                            )
                        };
                        if r.is_err() || read_bytes == 0 {
                            break;
                        }
                        data.extend_from_slice(&buf[..read_bytes as usize]);
                    }
                    streams.push(AlternateStream {
                        name: stream_name,
                        data,
                    });
                }
            }

            let next = unsafe {
                FindNextStreamW(
                    find_handle,
                    (&mut find_data as *mut WIN32_FIND_STREAM_DATA).cast(),
                )
            };
            if let Err(e) = next {
                if e.code().0 as u32 == ERROR_HANDLE_EOF.0 {
                    break;
                }
                break;
            }
        }

        let _ = std::io::sink().write_all(&[]);
        Ok(streams)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NtfsFileId {
    pub volume_serial: u64,
    pub file_id_high: u64,
    pub file_id_low: u64,
}

/// Queries the 128-bit NTFS/ReFS file identifier (falling back to 64-bit file index on older filesystems).
pub fn query_ntfs_file_id(path: &Path) -> EngineResult<NtfsFileId> {
    let (_, wide) = to_win32_path_wide(path)?;
    let handle = open_handle_read_attrs(&wide)?;

    let mut id_info = FILE_ID_INFO::default();
    let res = unsafe {
        GetFileInformationByHandleEx(
            handle.0,
            FileIdInfo,
            (&raw mut id_info).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if res.is_ok() {
        let id128 = u128::from_le_bytes(id_info.FileId.Identifier);
        return Ok(NtfsFileId {
            volume_serial: id_info.VolumeSerialNumber,
            file_id_high: (id128 >> 64) as u64,
            file_id_low: id128 as u64,
        });
    }

    let mut basic = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle.0, &mut basic) }.map_err(|e| EngineError::Io {
        context: format!("querying Win32 file ID on {}", path.display()),
        source: std::io::Error::from_raw_os_error(e.code().0),
    })?;
    Ok(NtfsFileId {
        volume_serial: u64::from(basic.dwVolumeSerialNumber),
        file_id_high: 0,
        file_id_low: ((basic.nFileIndexHigh as u64) << 32) | (basic.nFileIndexLow as u64),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn cross_volume_copy_preserves_zone_identifier_and_timestamps() {
        let dir = TempDir::new().expect("tempdir");
        let src = dir.path().join("downloaded-invoice.pdf");
        let dst = dir
            .path()
            .join("sub")
            .join("Acme - Invoice - 2026-11-30.pdf");
        std::fs::write(&src, b"%PDF-1.4 sample invoice payload").expect("write src");

        let motw = b"[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=https://example.invalid/\r\n";
        write_ads_stream(&src, ":Zone.Identifier:$DATA", motw).expect("write motw");

        let ops = Win32FileOps;
        let before = ops.snapshot(&src).expect("snapshot");
        let copied_hash = ops.copy_preserving_metadata(&src, &dst).expect("copy");
        assert_eq!(copied_hash, before.blake3);

        let after_dst = ops.snapshot(&dst).expect("dst snapshot");
        assert_eq!(after_dst.mtime_ns, before.mtime_ns);

        let streams = ops.read_ads_streams(&dst).expect("ads");
        let zone = streams
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(":Zone.Identifier:$DATA"))
            .expect("Zone.Identifier preserved");
        assert_eq!(zone.data.as_slice(), motw);
    }

    #[test]
    fn long_path_over_260_chars_works() {
        let dir = TempDir::new().expect("tempdir");
        let deep = dir
            .path()
            .join("a".repeat(80))
            .join("b".repeat(80))
            .join("c".repeat(80));
        let ops = Win32FileOps;
        ops.ensure_dir_all(&deep).expect("mkdir deep");
        let src = deep.join("origin.txt");
        let dst = deep.join("renamed.txt");
        let (ext_src, _) = to_win32_path_wide(&src).expect("ext");
        std::fs::write(&ext_src, b"long path test").expect("write long");
        assert!(src.to_string_lossy().len() > 260);
        ops.move_same_volume(&src, &dst).expect("move long path");
        assert!(ops.exists_case_insensitive(&dst).expect("exists"));
    }
}
