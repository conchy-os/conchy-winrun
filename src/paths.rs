//! XDG directory resolution for `conchy-winrun`.
//!
//! Architectural decision D5: a single shared Wine/Proton prefix per user at
//! `$XDG_DATA_HOME/conchy-winrun/prefix` (`~/.local/share/conchy-winrun/prefix`).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Resolved filesystem locations used by `conchy-winrun`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinrunPaths {
    /// Shared per-user Wine/Proton prefix (`$XDG_DATA_HOME/conchy-winrun/prefix`).
    pub prefix: PathBuf,
    /// Persistent trust database (`$XDG_STATE_HOME/conchy-winrun/trusted.json`).
    pub trusted_file: PathBuf,
    /// User desktop entries directory (`$XDG_DATA_HOME/applications`).
    pub applications_dir: PathBuf,
}

impl WinrunPaths {
    /// Resolve paths from process environment variables and optional CLI prefix override.
    pub fn resolve_from_env(prefix_override: Option<PathBuf>) -> Result<Self> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .context("HOME environment variable is not set")?;

        let xdg_data_home = env_abs_path("XDG_DATA_HOME");
        let xdg_state_home = env_abs_path("XDG_STATE_HOME");
        let env_prefix = std::env::var_os("CONCHY_WINRUN_PREFIX")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty());

        let effective_prefix = prefix_override.or(env_prefix);

        Ok(Self::resolve_with(
            &home,
            xdg_data_home.as_deref(),
            xdg_state_home.as_deref(),
            effective_prefix.as_deref(),
        ))
    }

    /// Pure resolution helper for unit tests.
    pub fn resolve_with(
        home: &Path,
        xdg_data_home: Option<&Path>,
        xdg_state_home: Option<&Path>,
        prefix_override: Option<&Path>,
    ) -> Self {
        let data_home = xdg_data_home
            .filter(|p| p.is_absolute())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| home.join(".local/share"));

        let state_home = xdg_state_home
            .filter(|p| p.is_absolute())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| home.join(".local/state"));

        let prefix = prefix_override
            .map(Path::to_path_buf)
            .unwrap_or_else(|| data_home.join("conchy-winrun/prefix"));

        let trusted_file = state_home.join("conchy-winrun/trusted.json");
        let applications_dir = data_home.join("applications");

        Self {
            prefix,
            trusted_file,
            applications_dir,
        }
    }
}

fn env_abs_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_default_xdg_paths_from_home() {
        let paths = WinrunPaths::resolve_with(Path::new("/home/alice"), None, None, None);
        assert_eq!(
            paths.prefix,
            PathBuf::from("/home/alice/.local/share/conchy-winrun/prefix")
        );
        assert_eq!(
            paths.trusted_file,
            PathBuf::from("/home/alice/.local/state/conchy-winrun/trusted.json")
        );
        assert_eq!(
            paths.applications_dir,
            PathBuf::from("/home/alice/.local/share/applications")
        );
    }

    #[test]
    fn respects_absolute_xdg_overrides() {
        let paths = WinrunPaths::resolve_with(
            Path::new("/home/alice"),
            Some(Path::new("/tmp/xdg-data")),
            Some(Path::new("/tmp/xdg-state")),
            None,
        );
        assert_eq!(
            paths.prefix,
            PathBuf::from("/tmp/xdg-data/conchy-winrun/prefix")
        );
        assert_eq!(
            paths.trusted_file,
            PathBuf::from("/tmp/xdg-state/conchy-winrun/trusted.json")
        );
        assert_eq!(
            paths.applications_dir,
            PathBuf::from("/tmp/xdg-data/applications")
        );
    }

    #[test]
    fn ignores_relative_xdg_vars_and_applies_prefix_override() {
        let paths = WinrunPaths::resolve_with(
            Path::new("/home/alice"),
            Some(Path::new("relative/data")),
            Some(Path::new("relative/state")),
            Some(Path::new("/srv/custom-prefix")),
        );
        assert_eq!(paths.prefix, PathBuf::from("/srv/custom-prefix"));
        assert_eq!(
            paths.trusted_file,
            PathBuf::from("/home/alice/.local/state/conchy-winrun/trusted.json")
        );
        assert_eq!(
            paths.applications_dir,
            PathBuf::from("/home/alice/.local/share/applications")
        );
    }
}
