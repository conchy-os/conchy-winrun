//! Wine/Proton backend selection and command construction.
//!
//! Prefers `umu-run` (Proton) when installed, falling back to `wine`.
//! `.msi` installers are executed via `msiexec /i <file>`.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::Serialize;

/// User-selectable backend mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum BackendChoice {
    /// Prefer `umu-run`, fall back to `wine`.
    #[default]
    Auto,
    /// Force `umu-run` (Proton).
    Umu,
    /// Force `wine`.
    Wine,
}

/// Resolved execution backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackendKind {
    UmuRun,
    Wine,
}

impl BackendKind {
    pub fn binary_name(self) -> &'static str {
        match self {
            Self::UmuRun => "umu-run",
            Self::Wine => "wine",
        }
    }
}

/// Detected Windows payload type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FileKind {
    Exe,
    Msi,
}

impl FileKind {
    /// Classify target path by extension (`.msi` vs `.exe`/other PE).
    pub fn from_path(path: &Path) -> Self {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("msi") => Self::Msi,
            _ => Self::Exe,
        }
    }
}

/// Located backend executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backend {
    pub kind: BackendKind,
    pub executable: PathBuf,
}

/// Concrete command and environment to spawn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LaunchSpec {
    pub backend: BackendKind,
    pub file_kind: FileKind,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

/// Return directories from the `PATH` environment variable.
pub fn path_dirs_from_env() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|raw| std::env::split_paths(&raw).collect())
        .unwrap_or_default()
}

/// Detect the execution backend from an explicit list of search directories.
pub fn detect_backend_in_paths(choice: BackendChoice, search_paths: &[PathBuf]) -> Result<Backend> {
    match choice {
        BackendChoice::Auto => {
            if let Some(exe) = find_executable("umu-run", search_paths) {
                return Ok(Backend {
                    kind: BackendKind::UmuRun,
                    executable: exe,
                });
            }
            if let Some(exe) = find_executable("wine", search_paths) {
                return Ok(Backend {
                    kind: BackendKind::Wine,
                    executable: exe,
                });
            }
            bail!(
                "Neither 'umu-run' nor 'wine' was found in PATH. Install umu-launcher or wine to run Windows programs."
            );
        }
        BackendChoice::Umu => {
            if let Some(exe) = find_executable("umu-run", search_paths) {
                Ok(Backend {
                    kind: BackendKind::UmuRun,
                    executable: exe,
                })
            } else {
                bail!("Requested backend 'umu-run' was not found in PATH.");
            }
        }
        BackendChoice::Wine => {
            if let Some(exe) = find_executable("wine", search_paths) {
                Ok(Backend {
                    kind: BackendKind::Wine,
                    executable: exe,
                })
            } else {
                bail!("Requested backend 'wine' was not found in PATH.");
            }
        }
    }
}

/// Build the exact command line and environment variables for launching `target`.
pub fn build_launch_spec(
    backend: &Backend,
    target: &Path,
    extra_args: &[String],
    prefix: &Path,
) -> LaunchSpec {
    let file_kind = FileKind::from_path(target);
    let target_str = target.to_string_lossy().into_owned();

    let mut args = Vec::new();
    match file_kind {
        FileKind::Msi => {
            args.push("msiexec".to_string());
            args.push("/i".to_string());
            args.push(target_str);
        }
        FileKind::Exe => {
            args.push(target_str);
        }
    }
    args.extend(extra_args.iter().cloned());

    let mut env = BTreeMap::new();
    env.insert(
        "WINEPREFIX".to_string(),
        prefix.to_string_lossy().into_owned(),
    );
    if backend.kind == BackendKind::UmuRun {
        // Standard non-Steam identifier for umu-launcher.
        env.insert("GAMEID".to_string(), "0".to_string());
    }

    LaunchSpec {
        backend: backend.kind,
        file_kind,
        program: backend.executable.clone(),
        args,
        env,
    }
}

fn find_executable(name: &str, search_paths: &[PathBuf]) -> Option<PathBuf> {
    for dir in search_paths {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn make_exec(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
        let mut perms = fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&p, perms).unwrap();
        p
    }

    #[test]
    fn auto_prefers_umu_run_over_wine() {
        let dir = TempDir::new().unwrap();
        let umu = make_exec(dir.path(), "umu-run");
        let _wine = make_exec(dir.path(), "wine");

        let backend =
            detect_backend_in_paths(BackendChoice::Auto, &[dir.path().to_path_buf()]).unwrap();
        assert_eq!(backend.kind, BackendKind::UmuRun);
        assert_eq!(backend.executable, umu);
    }

    #[test]
    fn auto_falls_back_to_wine() {
        let dir = TempDir::new().unwrap();
        let wine = make_exec(dir.path(), "wine");

        let backend =
            detect_backend_in_paths(BackendChoice::Auto, &[dir.path().to_path_buf()]).unwrap();
        assert_eq!(backend.kind, BackendKind::Wine);
        assert_eq!(backend.executable, wine);
    }

    #[test]
    fn ignores_non_executable_files() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("umu-run"), "not executable").unwrap();
        let wine = make_exec(dir.path(), "wine");

        let backend =
            detect_backend_in_paths(BackendChoice::Auto, &[dir.path().to_path_buf()]).unwrap();
        assert_eq!(backend.kind, BackendKind::Wine);
        assert_eq!(backend.executable, wine);
    }

    #[test]
    fn errors_when_no_backend_found() {
        let dir = TempDir::new().unwrap();
        let err =
            detect_backend_in_paths(BackendChoice::Auto, &[dir.path().to_path_buf()]).unwrap_err();
        assert!(err.to_string().contains("umu-run"));
        assert!(err.to_string().contains("wine"));
    }

    #[test]
    fn builds_exe_and_msi_launch_specs() {
        let umu = Backend {
            kind: BackendKind::UmuRun,
            executable: PathBuf::from("/usr/bin/umu-run"),
        };
        let prefix = Path::new("/home/alice/.local/share/conchy-winrun/prefix");

        let exe_spec = build_launch_spec(
            &umu,
            Path::new("/tmp/app.exe"),
            &["--silent".to_string()],
            prefix,
        );
        assert_eq!(exe_spec.file_kind, FileKind::Exe);
        assert_eq!(exe_spec.args, vec!["/tmp/app.exe", "--silent"]);
        assert_eq!(
            exe_spec.env.get("WINEPREFIX").unwrap(),
            prefix.to_str().unwrap()
        );
        assert_eq!(exe_spec.env.get("GAMEID").unwrap(), "0");

        let wine = Backend {
            kind: BackendKind::Wine,
            executable: PathBuf::from("/usr/bin/wine"),
        };
        let msi_spec = build_launch_spec(&wine, Path::new("/tmp/Installer.MSI"), &[], prefix);
        assert_eq!(msi_spec.file_kind, FileKind::Msi);
        assert_eq!(msi_spec.args, vec!["msiexec", "/i", "/tmp/Installer.MSI"]);
        assert!(!msi_spec.env.contains_key("GAMEID"));
    }
}
