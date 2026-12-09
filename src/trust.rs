//! Persistent per-file trust store (`$XDG_STATE_HOME/conchy-winrun/trusted.json`).
//!
//! Each trusted entry binds a canonical file path to its SHA-256 digest so that
//! replacing an executable on disk invalidates prior trust and re-triggers confirmation.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const STORE_VERSION: u32 = 1;

/// Single trusted executable record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustEntry {
    pub path: PathBuf,
    pub sha256: String,
}

/// On-disk trust database serialized as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustStore {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub trusted: Vec<TrustEntry>,
}

fn default_version() -> u32 {
    STORE_VERSION
}

impl Default for TrustStore {
    fn default() -> Self {
        Self {
            version: STORE_VERSION,
            trusted: Vec::new(),
        }
    }
}

impl TrustStore {
    /// Load trust store from disk, returning an empty store if the file does not exist yet.
    pub fn load(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(text) => {
                let store: Self = serde_json::from_str(&text).with_context(|| {
                    format!("failed to parse trust store at {}", path.display())
                })?;
                Ok(store)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err)
                .with_context(|| format!("failed to read trust store at {}", path.display())),
        }
    }

    /// Persist trust store atomically to disk.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create state directory {}", parent.display())
            })?;
        }
        let body =
            serde_json::to_string_pretty(self).context("failed to serialize trust store")? + "\n";
        let tmp_name = format!(".trusted.json.tmp.{}", std::process::id());
        let tmp_path = path
            .parent()
            .map(|p| p.join(&tmp_name))
            .unwrap_or_else(|| PathBuf::from(&tmp_name));

        fs::write(&tmp_path, body).with_context(|| {
            format!(
                "failed to write temporary trust file {}",
                tmp_path.display()
            )
        })?;
        fs::rename(&tmp_path, path)
            .with_context(|| format!("failed to persist trust store at {}", path.display()))?;
        Ok(())
    }

    /// Returns true if `(path, sha256)` is already trusted.
    pub fn is_trusted(&self, path: &Path, sha256: &str) -> bool {
        self.trusted
            .iter()
            .any(|e| e.path == path && e.sha256.eq_ignore_ascii_case(sha256))
    }

    /// Record `(path, sha256)` as trusted, replacing any stale hash for the same path.
    pub fn trust(&mut self, path: PathBuf, sha256: String) {
        if let Some(existing) = self.trusted.iter_mut().find(|e| e.path == path) {
            existing.sha256 = sha256;
        } else {
            self.trusted.push(TrustEntry { path, sha256 });
        }
    }

    /// Remove a path from the trust store. Returns true if an entry was removed.
    pub fn revoke(&mut self, path: &Path) -> bool {
        let before = self.trusted.len();
        self.trusted.retain(|e| e.path != path);
        self.trusted.len() != before
    }
}

/// Compute lowercase hex SHA-256 digest of a file.
pub fn hash_file(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)
        .with_context(|| format!("failed to open {} for hashing", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .with_context(|| format!("failed to read {} for hashing", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(hex_lower(&digest))
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn hashes_and_persists_trust_entries() {
        let dir = TempDir::new().unwrap();
        let exe = dir.path().join("setup.exe");
        fs::write(&exe, b"MZ\x90\x00test-binary").unwrap();

        let digest1 = hash_file(&exe).unwrap();
        assert_eq!(digest1.len(), 64);

        let store_path = dir.path().join("state/conchy-winrun/trusted.json");
        let mut store = TrustStore::load(&store_path).unwrap();
        assert!(!store.is_trusted(&exe, &digest1));

        store.trust(exe.clone(), digest1.clone());
        store.save(&store_path).unwrap();

        let reloaded = TrustStore::load(&store_path).unwrap();
        assert!(reloaded.is_trusted(&exe, &digest1));

        // Modifying the binary invalidates trust.
        fs::write(&exe, b"MZ\x90\x00modified-binary").unwrap();
        let digest2 = hash_file(&exe).unwrap();
        assert_ne!(digest1, digest2);
        assert!(!reloaded.is_trusted(&exe, &digest2));
    }

    #[test]
    fn trust_updates_existing_path_without_duplicates() {
        let mut store = TrustStore::default();
        let p = PathBuf::from("/tmp/app.exe");
        store.trust(p.clone(), "aaa".into());
        store.trust(p.clone(), "bbb".into());
        assert_eq!(store.trusted.len(), 1);
        assert!(store.is_trusted(&p, "bbb"));
        assert!(!store.is_trusted(&p, "aaa"));
        assert!(store.revoke(&p));
        assert!(store.trusted.is_empty());
    }
}
