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

    pub fn read_raw(&self, path: &Path) -> Result<Vec<u8>, MailError> {
        let target = if path.is_relative() {
            self.root.join(path)
        } else {
            path.to_path_buf()
        };
        Ok(fs::read(target)?)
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
