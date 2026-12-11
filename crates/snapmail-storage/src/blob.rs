use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use snapmail_core::MailError;

#[derive(Debug, Clone)]
pub struct BlobStore {
    root: PathBuf,
}

impl BlobStore {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, MailError> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn write_raw(&self, raw: &[u8]) -> Result<(String, PathBuf), MailError> {
        let sha256_hex = compute_sha256_hex(raw);
        let prefix = &sha256_hex[..2];
        let rel_path = PathBuf::from(prefix).join(format!("{sha256_hex}.eml"));
        let full_path = self.root.join(&rel_path);

        if !full_path.exists() {
            if let Some(parent) = full_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&full_path, raw)?;
        }

        Ok((sha256_hex, rel_path))
    }

    fn resolve_safe_path(&self, path: &Path) -> Result<PathBuf, MailError> {
        use std::path::Component;
        if path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_) | Component::RootDir))
        {
            return Err(MailError::Storage(format!(
                "refusing unsafe blob path: {}",
                path.display()
            )));
        }
        Ok(self.root.join(path))
    }

    pub fn read_raw(&self, path: &Path) -> Result<Vec<u8>, MailError> {
        let target = self.resolve_safe_path(path)?;
        let canon_root = fs::canonicalize(&self.root)?;
        let canon_target = fs::canonicalize(&target)?;
        if !canon_target.starts_with(&canon_root) {
            return Err(MailError::Storage(format!(
                "refusing blob path outside root: {}",
                path.display()
            )));
        }
        Ok(fs::read(canon_target)?)
    }

    pub fn size_bytes(&self, path: &Path) -> Option<u64> {
        let target = self.resolve_safe_path(path).ok()?;
        fs::metadata(target).ok().map(|m| m.len())
    }

    pub fn delete_if_exists(&self, path: &Path) -> Result<(), MailError> {
        let target = self.resolve_safe_path(path)?;
        if !target.exists() {
            return Ok(());
        }
        let canon_root = fs::canonicalize(&self.root)?;
        let canon_target = fs::canonicalize(&target)?;
        if !canon_target.starts_with(&canon_root) {
            return Err(MailError::Storage(format!(
                "refusing to delete blob path outside root: {}",
                path.display()
            )));
        }
        match fs::remove_file(canon_target) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(MailError::Io(e)),
        }
    }
}

pub fn compute_sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}
