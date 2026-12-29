//! End-to-end CLI integration tests for `conchy-winrun`.
//!
//! Every test runs inside an isolated temporary XDG environment with fake
//! `umu-run` / `wine` shims on `PATH` and never invokes real Wine or Proton.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use tempfile::TempDir;

struct TestEnv {
    root: TempDir,
    bin_dir: PathBuf,
    data_home: PathBuf,
    state_home: PathBuf,
    home: PathBuf,
}

impl TestEnv {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let bin_dir = root.path().join("bin");
        let data_home = root.path().join("xdg-data");
        let state_home = root.path().join("xdg-state");
        let home = root.path().join("home");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::create_dir_all(&data_home).unwrap();
        fs::create_dir_all(&state_home).unwrap();
        fs::create_dir_all(&home).unwrap();
        Self {
            root,
            bin_dir,
            data_home,
            state_home,
            home,
        }
    }

    fn install_fake_backend(&self, name: &str, script_body: &str) -> PathBuf {
        let path = self.bin_dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{script_body}\n")).unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms).unwrap();
        path
    }

    fn create_sample_file(&self, name: &str, content: &[u8]) -> PathBuf {
        let path = self.root.path().join(name);
        fs::write(&path, content).unwrap();
        path
    }

    fn run_cli(&self, args: &[&str], stdin_data: Option<&str>) -> Output {
        let bin = env!("CARGO_BIN_EXE_conchy-winrun");
        let mut cmd = Command::new(bin);
        cmd.args(args)
            .env_clear()
            .env("HOME", &self.home)
            .env("XDG_DATA_HOME", &self.data_home)
            .env("XDG_STATE_HOME", &self.state_home)
            .env("PATH", &self.bin_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if stdin_data.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }

        let mut child = cmd.spawn().unwrap();
        if let Some(input) = stdin_data {
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(input.as_bytes()).unwrap();
        }
        child.wait_with_output().unwrap()
    }
}

#[test]
fn dry_run_prefers_umu_run_and_has_no_side_effects() {
    let env = TestEnv::new();
    env.install_fake_backend("umu-run", "exit 0");
    env.install_fake_backend("wine", "exit 0");
    let exe = env.create_sample_file("demo.exe", b"MZ\x90\x00demo");

    let out = env.run_cli(&["--dry-run", "--json", exe.to_str().unwrap()], None);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["dry_run"], true);
    assert_eq!(json["trusted"], false);
    assert_eq!(json["needs_confirmation"], true);
    assert_eq!(json["launch"]["backend"], "umu-run");
    assert_eq!(json["launch"]["file_kind"], "exe");
    assert_eq!(json["launch"]["env"]["GAMEID"], "0");
    assert_eq!(
        json["prefix"],
        env.data_home.join("conchy-winrun/prefix").to_str().unwrap()
    );
    assert!(!env.state_home.join("conchy-winrun/trusted.json").exists());
    assert!(!env.data_home.join("conchy-winrun/prefix").exists());
}

#[test]
fn dry_run_falls_back_to_wine_and_uses_msiexec_for_msi() {
    let env = TestEnv::new();
    env.install_fake_backend("wine", "exit 0");
    let msi = env.create_sample_file("installer.msi", b"\xd0\xcf\x11\xe0fake-msi");

    let out = env.run_cli(&["--dry-run", "--json", msi.to_str().unwrap()], None);
    assert!(out.status.success());

    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["launch"]["backend"], "wine");
    assert_eq!(json["launch"]["file_kind"], "msi");
    let args = json["launch"]["args"].as_array().unwrap();
    assert_eq!(args[0], "msiexec");
    assert_eq!(args[1], "/i");
    assert_eq!(args[2], fs::canonicalize(&msi).unwrap().to_str().unwrap());
}

#[test]
fn untrusted_prompt_cancels_on_no_and_persists_on_trust() {
    let env = TestEnv::new();
    let log_file = env.root.path().join("invocations.log");
    env.install_fake_backend(
        "umu-run",
        &format!("echo \"$WINEPREFIX|$*\" >> \"{}\"", log_file.display()),
    );
    let exe = env.create_sample_file("setup.exe", b"MZ\x90\x00v1");

    // 1. Declining the prompt aborts with exit code 2 without launching backend.
    let cancel = env.run_cli(&[exe.to_str().unwrap()], Some("n\n"));
    assert_eq!(cancel.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&cancel.stderr);
    assert!(stderr.contains("This is a Windows program. Run it?"));
    assert!(!log_file.exists());

    // 2. Answering 't' trusts the file and runs it.
    let trusted = env.run_cli(&[exe.to_str().unwrap()], Some("t\n"));
    assert!(trusted.status.success());
    assert!(env.state_home.join("conchy-winrun/trusted.json").exists());
    assert!(log_file.exists());

    // 3. Subsequent run succeeds with no stdin (no prompt needed).
    let second = env.run_cli(&["--json", exe.to_str().unwrap()], None);
    assert!(second.status.success());
    let json: Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(json["trusted"], true);
    assert_eq!(json["needs_confirmation"], false);

    // 4. Modifying the file invalidates trust and re-triggers the prompt.
    fs::write(&exe, b"MZ\x90\x00v2-modified").unwrap();
    let modified = env.run_cli(&[exe.to_str().unwrap()], Some("n\n"));
    assert_eq!(modified.status.code(), Some(2));
}

#[test]
fn yes_runs_without_persisting_trust_and_trust_flag_persists() {
    let env = TestEnv::new();
    env.install_fake_backend("wine", "exit 0");
    let exe = env.create_sample_file("tool.exe", b"MZ\x90\x00tool");

    let run_yes = env.run_cli(&["--yes", "--json", exe.to_str().unwrap()], None);
    assert!(run_yes.status.success());
    let json: Value = serde_json::from_slice(&run_yes.stdout).unwrap();
    assert_eq!(json["trusted"], false);
    assert!(!env.state_home.join("conchy-winrun/trusted.json").exists());

    let run_trust = env.run_cli(&["--trust", "--json", exe.to_str().unwrap()], None);
    assert!(run_trust.status.success());
    let json2: Value = serde_json::from_slice(&run_trust.stdout).unwrap();
    assert_eq!(json2["trusted"], true);
    assert!(env.state_home.join("conchy-winrun/trusted.json").exists());
}

#[test]
fn post_installer_generates_desktop_entry_for_new_windows_app() {
    let env = TestEnv::new();
    // Fake umu-run simulates an installer creating a new app + an uninstaller in WINEPREFIX.
    env.install_fake_backend(
        "umu-run",
        r#"
PATH="$PATH:/usr/bin:/bin"
mkdir -p "$WINEPREFIX/drive_c/Program Files/Acme Studio"
printf 'MZ' > "$WINEPREFIX/drive_c/Program Files/Acme Studio/AcmeStudio.exe"
printf 'MZ' > "$WINEPREFIX/drive_c/Program Files/Acme Studio/unins000.exe"
exit 0
"#,
    );
    let installer = env.create_sample_file("acme-setup.exe", b"MZ\x90\x00installer");

    let out = env.run_cli(&["--yes", "--json", installer.to_str().unwrap()], None);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    let generated = json["generated_desktop_files"].as_array().unwrap();
    assert_eq!(generated.len(), 1);

    let desktop_path = PathBuf::from(generated[0].as_str().unwrap());
    assert_eq!(
        desktop_path,
        env.data_home
            .join("applications/conchy-winrun-acmestudio.desktop")
    );
    let desktop_text = fs::read_to_string(&desktop_path).unwrap();
    assert!(desktop_text.contains("Name=AcmeStudio\n"));
    assert!(desktop_text.contains("Exec=conchy-winrun --yes \""));
    assert!(desktop_text.contains("AcmeStudio.exe\""));
}

#[test]
fn scan_only_generates_desktop_entries_without_launching() {
    let env = TestEnv::new();
    let exe = env
        .data_home
        .join("conchy-winrun/prefix/drive_c/Program Files/NotepadPP/notepad++.exe");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(&exe, b"MZ").unwrap();

    let out = env.run_cli(&["--scan-only", "--json"], None);
    assert!(out.status.success());

    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    let generated = json["generated"].as_array().unwrap();
    assert_eq!(generated.len(), 1);
    let desktop_path = Path::new(generated[0]["desktop_path"].as_str().unwrap());
    assert!(desktop_path.is_file());
}

#[test]
fn desktop_resource_declares_required_windows_mime_types() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let desktop = fs::read_to_string(manifest_dir.join("resources/conchy-winrun.desktop")).unwrap();
    assert!(
        desktop
            .lines()
            .any(|line| line == "Exec=conchy-winrun --gui %f")
    );
    assert!(desktop.lines().any(|line| line == "Terminal=false"));
    for mime in [
        "application/x-ms-dos-executable",
        "application/vnd.microsoft.portable-executable",
        "application/x-msi",
        "application/x-msdownload",
    ] {
        assert!(
            desktop.contains(mime),
            "resources/conchy-winrun.desktop missing MIME type {mime}"
        );
    }
}

#[test]
fn desktop_launch_fails_closed_without_a_session_bus() {
    let env = TestEnv::new();
    let marker = env.root.path().join("launched");
    env.install_fake_backend("wine", &format!("echo ran > '{}'", marker.display()));
    let exe = env.create_sample_file("Setup test.EXE", b"MZ");
    // Even piped approval must not replace a missing desktop confirmation.
    let output = env.run_cli(&["--gui", exe.to_str().unwrap()], Some("t\n"));
    assert!(!output.status.success());
    assert!(!marker.exists());
    assert!(!env.state_home.join("conchy-winrun/trusted.json").exists());
}
