//! End-to-end launcher orchestration: trust gate, backend invocation, and post-launch scanning.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::backend::{BackendChoice, LaunchSpec, build_launch_spec, detect_backend_in_paths};
use crate::desktop::{PrefixSnapshot, diff_and_generate};
use crate::paths::WinrunPaths;
use crate::trust::{TrustStore, hash_file};

/// User decision from the first-run confirmation prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmationAction {
    /// Execute this time only without persisting trust.
    RunOnce,
    /// Persist trust for this file hash and execute.
    TrustAndRun,
    /// Abort execution.
    Cancel,
}

/// Options controlling a single launch request.
#[derive(Debug, Clone)]
pub struct RunOptions {
    pub target: PathBuf,
    pub args: Vec<String>,
    pub yes: bool,
    pub trust: bool,
    pub dry_run: bool,
    pub no_scan: bool,
    pub json: bool,
    pub backend_choice: BackendChoice,
}

/// Structured result of a launch (also rendered when `--json` is requested).
#[derive(Debug, Clone, Serialize)]
pub struct RunReport {
    pub target: PathBuf,
    pub sha256: String,
    pub prefix: PathBuf,
    pub trusted: bool,
    pub needs_confirmation: bool,
    pub confirmed: bool,
    pub dry_run: bool,
    pub launch: LaunchSpec,
    pub exit_code: Option<i32>,
    pub generated_desktop_files: Vec<PathBuf>,
}

/// Execute `conchy-winrun` workflow with an injectable confirmation prompter and `PATH` list.
pub fn run_with_prompter<F>(
    opts: &RunOptions,
    paths: &WinrunPaths,
    search_paths: &[PathBuf],
    prompter: F,
) -> Result<RunReport>
where
    F: FnOnce(&Path) -> Result<ConfirmationAction>,
{
    if !opts.target.exists() {
        bail!("Target file does not exist: {}", opts.target.display());
    }
    if !opts.target.is_file() {
        bail!("Target path is not a file: {}", opts.target.display());
    }

    let canonical_target = fs::canonicalize(&opts.target)
        .with_context(|| format!("failed to canonicalize {}", opts.target.display()))?;
    let sha256 = hash_file(&canonical_target)?;

    let mut store = TrustStore::load(&paths.trusted_file)?;
    let already_trusted = store.is_trusted(&canonical_target, &sha256);

    let backend = detect_backend_in_paths(opts.backend_choice, search_paths)?;
    let launch = build_launch_spec(&backend, &canonical_target, &opts.args, &paths.prefix);

    let needs_confirmation = !already_trusted && !opts.yes && !opts.trust;

    if opts.dry_run {
        return Ok(RunReport {
            target: canonical_target,
            sha256,
            prefix: paths.prefix.clone(),
            trusted: already_trusted,
            needs_confirmation,
            confirmed: !needs_confirmation,
            dry_run: true,
            launch,
            exit_code: None,
            generated_desktop_files: Vec::new(),
        });
    }

    let mut is_trusted_after = already_trusted;
    if !already_trusted {
        if opts.trust {
            store.trust(canonical_target.clone(), sha256.clone());
            store.save(&paths.trusted_file)?;
            is_trusted_after = true;
        } else if !opts.yes {
            match prompter(&canonical_target)? {
                ConfirmationAction::RunOnce => {}
                ConfirmationAction::TrustAndRun => {
                    store.trust(canonical_target.clone(), sha256.clone());
                    store.save(&paths.trusted_file)?;
                    is_trusted_after = true;
                }
                ConfirmationAction::Cancel => {
                    return Ok(RunReport {
                        target: canonical_target,
                        sha256,
                        prefix: paths.prefix.clone(),
                        trusted: false,
                        needs_confirmation: true,
                        confirmed: false,
                        dry_run: false,
                        launch,
                        exit_code: Some(2),
                        generated_desktop_files: Vec::new(),
                    });
                }
            }
        }
    }

    fs::create_dir_all(&paths.prefix).with_context(|| {
        format!(
            "failed to create Wine/Proton prefix directory {}",
            paths.prefix.display()
        )
    })?;

    let before = if opts.no_scan {
        None
    } else {
        Some(PrefixSnapshot::capture(&paths.prefix))
    };

    let mut cmd = Command::new(&launch.program);
    cmd.args(&launch.args);
    for (k, v) in &launch.env {
        cmd.env(k, v);
    }
    // Keep stdout clean for structured JSON output when `--json` is requested.
    if opts.json {
        cmd.stdout(Stdio::null());
    }

    let status = cmd.status().with_context(|| {
        format!(
            "failed to launch {} with backend {}",
            canonical_target.display(),
            launch.program.display()
        )
    })?;
    let exit_code = status.code().unwrap_or(1);

    let generated_desktop_files = if let Some(before_snap) = before {
        let after_snap = PrefixSnapshot::capture(&paths.prefix);
        diff_and_generate(
            &before_snap,
            &after_snap,
            &paths.prefix,
            &paths.applications_dir,
        )?
        .into_iter()
        .map(|app| app.desktop_path)
        .collect()
    } else {
        Vec::new()
    };

    Ok(RunReport {
        target: canonical_target,
        sha256,
        prefix: paths.prefix.clone(),
        trusted: is_trusted_after,
        needs_confirmation,
        confirmed: true,
        dry_run: false,
        launch,
        exit_code: Some(exit_code),
        generated_desktop_files,
    })
}
