//! CLI entrypoint for `conchy-winrun`.

mod gui;

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::Parser;
use serde::Serialize;

use conchy_winrun::backend::{BackendChoice, path_dirs_from_env};
use conchy_winrun::desktop::{DiscoveredApp, scan_all_and_generate};
use conchy_winrun::paths::WinrunPaths;
use conchy_winrun::runner::{ConfirmationAction, RunOptions, run_with_prompter};

/// Run Windows .exe and .msi files in Conchy OS via Proton (umu-run) or Wine.
#[derive(Debug, Parser)]
#[command(name = "conchy-winrun", version, about)]
struct Cli {
    /// Path to the Windows .exe or .msi file to run.
    #[arg(required_unless_present = "scan_only")]
    target: Option<PathBuf>,

    /// Additional arguments forwarded to the Windows program (after `--`).
    #[arg(last = true)]
    args: Vec<String>,

    /// Ask for confirmation through the Conchy desktop portal instead of stdin.
    #[arg(long)]
    gui: bool,

    /// Skip the first-run confirmation prompt for this invocation only.
    #[arg(short = 'y', long = "yes")]
    yes: bool,

    /// Trust this file (don't ask again for this file) and run without prompting.
    #[arg(long = "trust")]
    trust: bool,

    /// Resolve prefix, backend, and trust status without executing the Windows program.
    #[arg(long = "dry-run")]
    dry_run: bool,

    /// Emit machine-readable JSON output.
    #[arg(long = "json")]
    json: bool,

    /// Skip post-launch scanning for newly installed Windows applications.
    #[arg(long = "no-scan")]
    no_scan: bool,

    /// Scan the shared prefix and generate .desktop entries without launching a program.
    #[arg(long = "scan-only")]
    scan_only: bool,

    /// Execution backend selection (auto prefers umu-run, falls back to wine).
    #[arg(long = "backend", value_enum, default_value_t = BackendChoice::Auto)]
    backend: BackendChoice,

    /// Override the shared per-user Wine/Proton prefix directory.
    #[arg(long = "prefix")]
    prefix: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
struct ScanReport {
    prefix: PathBuf,
    applications_dir: PathBuf,
    generated: Vec<DiscoveredApp>,
}

fn main() -> ExitCode {
    match try_main() {
        Ok(code) => ExitCode::from(code),
        Err(err) => {
            eprintln!("conchy-winrun: {err:#}");
            ExitCode::from(1)
        }
    }
}

fn try_main() -> Result<u8> {
    let cli = Cli::parse();
    let paths = WinrunPaths::resolve_from_env(cli.prefix)?;

    if cli.scan_only {
        let generated = scan_all_and_generate(&paths.prefix, &paths.applications_dir)?;
        if cli.json {
            let report = ScanReport {
                prefix: paths.prefix,
                applications_dir: paths.applications_dir,
                generated,
            };
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else if generated.is_empty() {
            println!(
                "No Windows applications found in {}",
                paths.prefix.display()
            );
        } else {
            for app in &generated {
                println!(
                    "Generated {} -> {}",
                    app.desktop_path.display(),
                    app.exe_path.display()
                );
            }
        }
        return Ok(0);
    }

    let Some(target) = cli.target else {
        bail!("Missing target Windows executable or installer path");
    };

    let opts = RunOptions {
        target,
        args: cli.args,
        yes: cli.yes,
        trust: cli.trust,
        dry_run: cli.dry_run,
        no_scan: cli.no_scan,
        json: cli.json,
        backend_choice: cli.backend,
    };

    let search_paths = path_dirs_from_env();
    let prompt = if cli.gui { gui::prompt } else { prompt_user };
    let report = run_with_prompter(&opts, &paths, &search_paths, prompt)?;

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else if report.dry_run {
        println!(
            "Dry run: {} {} (WINEPREFIX={}, trusted={}, needs_confirmation={})",
            report.launch.program.display(),
            report.launch.args.join(" "),
            report.prefix.display(),
            report.trusted,
            report.needs_confirmation
        );
    } else if !report.confirmed {
        eprintln!("Cancelled.");
    } else if !report.generated_desktop_files.is_empty() {
        for path in &report.generated_desktop_files {
            eprintln!("Created launcher entry: {}", path.display());
        }
    }

    let code = report.exit_code.unwrap_or(0);
    Ok(u8::try_from(code.clamp(0, 255)).unwrap_or(1))
}

fn prompt_user(target: &Path) -> Result<ConfirmationAction> {
    let mut err = io::stderr().lock();
    writeln!(err, "This is a Windows program. Run it?")?;
    writeln!(err, "  File: {}", target.display())?;
    writeln!(err, "  [y] Yes (run once)")?;
    writeln!(err, "  [t] Trust (don't ask again for this file)")?;
    writeln!(err, "  [N] No (cancel)")?;
    write!(err, "Choice [y/t/N]: ")?;
    err.flush()?;

    let mut line = String::new();
    let mut stdin = io::stdin().lock();
    let n = stdin
        .read_line(&mut line)
        .context("failed to read confirmation input")?;
    if n == 0 {
        return Ok(ConfirmationAction::Cancel);
    }

    match line.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Ok(ConfirmationAction::RunOnce),
        "t" | "trust" | "always" => Ok(ConfirmationAction::TrustAndRun),
        _ => Ok(ConfirmationAction::Cancel),
    }
}
