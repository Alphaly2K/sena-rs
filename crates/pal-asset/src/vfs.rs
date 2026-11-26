#[cfg(any(feature="nfs", feature="smb"))]
use game_network::fs as native_fs;
#[cfg(not(any(feature="nfs", feature="smb")))]
use std::fs as native_fs;

use std::path::Path;

use crate::error::{AssetError, Result};

/// Synchronous project and save storage for an embedding host. Paths are
/// logical names rooted at the project path supplied to the engine.
pub trait HostFiles {
    fn size(&self, path: &Path) -> std::io::Result<u64>;
    fn read(&self, path: &Path, offset: usize, output: &mut [u8]) -> std::io::Result<()>;
    fn write_save(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()>;
    fn remove_save(&self, path: &Path) -> std::io::Result<()>;
    fn modified(&self, path: &Path) -> std::io::Result<std::time::SystemTime>;
}

thread_local! {
    static HOST: std::cell::RefCell<Option<std::rc::Rc<dyn HostFiles>>> = Default::default();
}

pub fn with_host_files<T>(files: std::rc::Rc<dyn HostFiles>, operation: impl FnOnce() -> T) -> T {
    struct Restore(Option<std::rc::Rc<dyn HostFiles>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            HOST.with(|host| host.replace(self.0.take()));
        }
    }
    let _restore = Restore(HOST.with(|host| host.replace(Some(files))));
    operation()
}

fn host_files() -> Option<std::rc::Rc<dyn HostFiles>> {
    HOST.with(|host| host.borrow().clone())
}

pub fn write_save(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(host) = host_files() {
        return host.write_save(path, bytes);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)
}

pub fn remove_save(path: &Path) -> std::io::Result<()> {
    if let Some(host) = host_files() {
        return host.remove_save(path);
    }
    std::fs::remove_file(path)
}

pub fn modified(path: &Path) -> std::io::Result<std::time::SystemTime> {
    if let Some(host) = host_files() {
        return host.modified(path);
    }
    std::fs::metadata(path)?.modified()
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub fn is_file(path: &Path) -> bool {
    if let Some(host) = host_files() {
        return host.size(path).is_ok();
    }
    native_fs::metadata(path).is_ok_and(|m| m.is_file())
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub fn file_len(path: &Path) -> Result<usize> {
    let len = match host_files() {
        Some(host) => host.size(path),
        None => native_fs::metadata(path).map(|metadata| metadata.len()),
    }.map_err(|error| AssetError::io(path, error))?;
    usize::try_from(len).map_err(|_| AssetError::Vfs {
        path: path.to_path_buf(),
        reason: format!("file is too large for this platform: {len} bytes"),
    })
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub fn read_all(path: &Path) -> Result<Vec<u8>> {
    if host_files().is_some() {
        return read_range(path, 0, file_len(path)?);
    }
    native_fs::read(path).map_err(|e| AssetError::io(path, e))
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub fn read_range(path: &Path, offset: usize, len: usize) -> Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};

    if let Some(host) = host_files() {
        let mut bytes = vec![0; len];
        host.read(path, offset, &mut bytes).map_err(|error| AssetError::io(path, error))?;
        return Ok(bytes);
    }
    let mut file = native_fs::File::open(path).map_err(|e| AssetError::io(path, e))?;
    file.seek(SeekFrom::Start(offset as u64))
        .map_err(|e| AssetError::io(path, e))?;
    let mut bytes = vec![0u8; len];
    file.read_exact(&mut bytes)
        .map_err(|e| AssetError::io(path, e))?;
    Ok(bytes)
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod wasm {
    use super::*;
    use js_sys::Uint8Array;
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_name = senaFileExists)]
        fn sena_file_exists(path: &str) -> bool;

        #[wasm_bindgen(js_name = senaFileSize)]
        fn sena_file_size(path: &str) -> f64;

        #[wasm_bindgen(js_name = senaReadFile)]
        fn sena_read_file(path: &str) -> Uint8Array;

        #[wasm_bindgen(js_name = senaReadRange)]
        fn sena_read_range(path: &str, offset: f64, len: f64) -> Uint8Array;
    }

    pub fn is_file(path: &Path) -> bool {
        sena_file_exists(&normalize_vfs_path(path))
    }

    pub fn file_len(path: &Path) -> Result<usize> {
        let normalized = normalize_vfs_path(path);
        let size = sena_file_size(&normalized);
        if !size.is_finite() || size < 0.0 {
            return Err(AssetError::Vfs {
                path: std::path::PathBuf::from(normalized),
                reason: "JavaScript VFS returned an invalid file size".to_owned(),
            });
        }
        Ok(size as usize)
    }

    pub fn read_all(path: &Path) -> Result<Vec<u8>> {
        let normalized = normalize_vfs_path(path);
        if normalized.is_empty() || !sena_file_exists(&normalized) {
            return Err(AssetError::Vfs {
                path: std::path::PathBuf::from(normalized),
                reason: "file not found".to_owned(),
            });
        }
        copy_uint8_array(sena_read_file(&normalized))
    }

    pub fn read_range(path: &Path, offset: usize, len: usize) -> Result<Vec<u8>> {
        let normalized = normalize_vfs_path(path);
        if normalized.is_empty() || !sena_file_exists(&normalized) {
            return Err(AssetError::Vfs {
                path: std::path::PathBuf::from(normalized),
                reason: "file not found".to_owned(),
            });
        }
        let bytes = copy_uint8_array(sena_read_range(&normalized, offset as f64, len as f64))?;
        if bytes.len() != len {
            return Err(AssetError::Vfs {
                path: std::path::PathBuf::from(normalized),
                reason: format!(
                    "range read returned {} bytes, expected {}",
                    bytes.len(),
                    len
                ),
            });
        }
        Ok(bytes)
    }

    fn copy_uint8_array(arr: Uint8Array) -> Result<Vec<u8>> {
        let len = arr.length() as usize;
        let mut out = vec![0u8; len];
        arr.copy_to(&mut out);
        Ok(out)
    }

    fn normalize_vfs_path(path: &Path) -> String {
        path.to_string_lossy()
            .replace('\\', "/")
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect::<Vec<_>>()
            .join("/")
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub use wasm::{file_len, is_file, read_all, read_range};

/// Local user data for network mounts; ordinary local games keep their save path.
pub fn save_directory(root:&Path)->std::path::PathBuf {
    #[cfg(any(feature="nfs", feature="smb"))]
    if let Ok(Some(user)) = game_network::fs::user_root(root) { return user; }
    root.join("save")
}
