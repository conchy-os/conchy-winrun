//! Post-installer `.desktop` generator for newly installed Windows applications.
//!
//! Captures a snapshot of `<prefix>/drive_c/Program Files`, `Program Files (x86)`,
//! and Start Menu shortcuts before and after launch. Newly discovered applications
//! get a user desktop entry at `$XDG_DATA_HOME/applications/conchy-winrun-<slug>.desktop`
//! invoking `conchy-winrun --yes "<exe>"` so they appear in `conchy-shell`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Serialize;

const MAX_SCAN_DEPTH: usize = 6;

/// Built-in Wine directories under Program Files that should not produce launcher entries.
const IGNORED_PROGRAM_DIRS: &[&str] = &[
    "common files",
    "internet explorer",
    "windows media player",
    "windows nt",
    "windows photo viewer",
];

/// Substrings in executable filenames that indicate installers, uninstallers, or helper tools.
const IGNORED_EXE_SUBSTRINGS: &[&str] = &[
    "uninstall",
    "uninst",
    "setup",
    "installer",
    "updater",
    "update",
    "crashreport",
    "crashhandler",
    "crashpad",
    "vcredist",
    "dxsetup",
    "maintenancetool",
    "notification_helper",
    "elevation_service",
];

/// Snapshot of candidate executables and Start Menu entries inside a Wine/Proton prefix.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PrefixSnapshot {
    pub program_exes: BTreeSet<PathBuf>,
    pub start_menu_entries: BTreeSet<PathBuf>,
}

/// Generated `.desktop` entry metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiscoveredApp {
    pub name: String,
    pub slug: String,
    pub exe_path: PathBuf,
    pub desktop_path: PathBuf,
}

impl PrefixSnapshot {
    /// Capture current state of Program Files and Start Menu directories in `prefix`.
    pub fn capture(prefix: &Path) -> Self {
        let mut snap = Self::default();
        let drive_c = prefix.join("drive_c");
        if !drive_c.is_dir() {
            return snap;
        }

        for dir_name in ["Program Files", "Program Files (x86)"] {
            let root = drive_c.join(dir_name);
            if root.is_dir() {
                scan_program_files(&root, &mut snap.program_exes);
            }
        }

        for menu_dir in start_menu_dirs(&drive_c) {
            if menu_dir.is_dir() {
                scan_start_menu(&menu_dir, &mut snap.start_menu_entries);
            }
        }

        snap
    }
}

/// Compare `before` and `after` snapshots and write `.desktop` files for newly installed apps.
pub fn diff_and_generate(
    before: &PrefixSnapshot,
    after: &PrefixSnapshot,
    prefix: &Path,
    apps_dir: &Path,
) -> Result<Vec<DiscoveredApp>> {
    let mut candidates: BTreeMap<PathBuf, String> = BTreeMap::new();

    // 1. Prefer Start Menu entries first because their filenames usually have clean display names.
    for entry in after
        .start_menu_entries
        .difference(&before.start_menu_entries)
    {
        if is_ignored_stem(entry) {
            continue;
        }
        let ext = entry
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        match ext.as_deref() {
            Some("lnk") => {
                if let Some(target_exe) = extract_lnk_target_exe(entry, prefix)
                    && is_candidate_exe(&target_exe)
                {
                    let key = canonical_or_self(&target_exe);
                    let display = display_name_from_stem(entry);
                    candidates.entry(key).or_insert(display);
                }
            }
            Some("exe") if is_candidate_exe(entry) => {
                let key = canonical_or_self(entry);
                let display = display_name_from_stem(entry);
                candidates.entry(key).or_insert(display);
            }
            _ => {}
        }
    }

    // 2. Include newly installed executables under Program Files / Program Files (x86).
    for exe in after.program_exes.difference(&before.program_exes) {
        if !is_candidate_exe(exe) {
            continue;
        }
        let key = canonical_or_self(exe);
        let display = display_name_for_exe(exe);
        candidates.entry(key).or_insert(display);
    }

    if candidates.is_empty() {
        return Ok(Vec::new());
    }

    fs::create_dir_all(apps_dir).with_context(|| {
        format!(
            "failed to create desktop applications directory {}",
            apps_dir.display()
        )
    })?;

    let mut generated = Vec::new();
    let mut used_slugs: BTreeSet<String> = BTreeSet::new();

    for (exe_path, name) in candidates {
        let base_slug = slugify(&name);
        let (slug, desktop_path) =
            pick_desktop_path(apps_dir, &base_slug, &exe_path, &mut used_slugs);
        let content = format_desktop_entry(&name, &exe_path);
        fs::write(&desktop_path, content)
            .with_context(|| format!("failed to write desktop entry {}", desktop_path.display()))?;
        generated.push(DiscoveredApp {
            name,
            slug,
            exe_path,
            desktop_path,
        });
    }

    Ok(generated)
}

/// Scan the entire prefix and generate `.desktop` files for all detected Windows apps.
pub fn scan_all_and_generate(prefix: &Path, apps_dir: &Path) -> Result<Vec<DiscoveredApp>> {
    let empty = PrefixSnapshot::default();
    let current = PrefixSnapshot::capture(prefix);
    diff_and_generate(&empty, &current, prefix, apps_dir)
}

/// Render a freedesktop `.desktop` file invoking `conchy-winrun --yes "<exe>"`.
pub fn format_desktop_entry(app_name: &str, exe_path: &Path) -> String {
    let clean_name: String = app_name
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string();
    let safe_name = if clean_name.is_empty() {
        "Windows Application".to_string()
    } else {
        clean_name
    };
    let escaped_exec = escape_desktop_exec_arg(&exe_path.to_string_lossy());
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={safe_name}\n\
         Exec=conchy-winrun --yes \"{escaped_exec}\"\n\
         Icon=application-x-executable\n\
         Terminal=false\n\
         Categories=Utility;\n\
         StartupNotify=true\n\
         X-Conchy-Winrun-Generated=true\n"
    )
}

/// Escape an argument placed inside double quotes in a `.desktop` `Exec=` line.
pub fn escape_desktop_exec_arg(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' | '"' | '$' | '`' => {
                out.push('\\');
                out.push(ch);
            }
            '%' => out.push_str("%%"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Convert an application name into a safe lowercase ASCII filename slug.
pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "app".to_string()
    } else {
        trimmed.to_string()
    }
}

fn pick_desktop_path(
    apps_dir: &Path,
    base_slug: &str,
    exe_path: &Path,
    used_slugs: &mut BTreeSet<String>,
) -> (String, PathBuf) {
    let expected_exec = format!(
        "Exec=conchy-winrun --yes \"{}\"",
        escape_desktop_exec_arg(&exe_path.to_string_lossy())
    );
    let mut suffix: usize = 1;
    loop {
        let slug = if suffix == 1 {
            base_slug.to_string()
        } else {
            format!("{base_slug}-{suffix}")
        };
        let candidate = apps_dir.join(format!("conchy-winrun-{slug}.desktop"));
        let already_same_target = fs::read_to_string(&candidate)
            .map(|text| text.lines().any(|l| l.trim() == expected_exec))
            .unwrap_or(false);

        if !used_slugs.contains(&slug) && (!candidate.exists() || already_same_target) {
            used_slugs.insert(slug.clone());
            return (slug, candidate);
        }
        suffix += 1;
    }
}

fn start_menu_dirs(drive_c: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![drive_c.join("ProgramData/Microsoft/Windows/Start Menu/Programs")];
    let users_dir = drive_c.join("users");
    if let Ok(entries) = fs::read_dir(&users_dir) {
        for entry in entries.flatten() {
            let user_dir = entry.path();
            if !user_dir.is_dir() {
                continue;
            }
            dirs.push(user_dir.join("AppData/Roaming/Microsoft/Windows/Start Menu/Programs"));
            dirs.push(user_dir.join("Start Menu/Programs"));
        }
    }
    dirs
}

fn scan_program_files(root: &Path, out: &mut BTreeSet<PathBuf>) {
    let Ok(top_entries) = fs::read_dir(root) else {
        return;
    };
    for entry in top_entries.flatten() {
        let path = entry.path();
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && IGNORED_PROGRAM_DIRS.contains(&name.to_ascii_lowercase().as_str())
        {
            continue;
        }
        walk_files(&path, 0, out, |p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        });
    }
}

fn scan_start_menu(root: &Path, out: &mut BTreeSet<PathBuf>) {
    walk_files(root, 0, out, |p| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("exe"))
    });
}

fn walk_files<F>(path: &Path, depth: usize, out: &mut BTreeSet<PathBuf>, predicate: F)
where
    F: Fn(&Path) -> bool + Copy,
{
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    if meta.is_file() {
        if predicate(path) {
            out.insert(path.to_path_buf());
        }
        return;
    }
    if meta.is_dir()
        && let Ok(entries) = fs::read_dir(path)
    {
        for entry in entries.flatten() {
            walk_files(&entry.path(), depth + 1, out, predicate);
        }
    }
}

fn is_candidate_exe(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    !is_ignored_stem(path)
}

fn is_ignored_stem(path: &Path) -> bool {
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return true;
    };
    let lower = stem.to_ascii_lowercase();
    if lower.starts_with("unins") {
        return true;
    }
    IGNORED_EXE_SUBSTRINGS
        .iter()
        .any(|needle| lower.contains(needle))
}

fn display_name_from_stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Windows Application")
        .to_string()
}

fn display_name_for_exe(exe: &Path) -> String {
    let stem = display_name_from_stem(exe);
    // If the executable name is generic (e.g., "app.exe" or "main.exe"), prefer its parent folder.
    let lower = stem.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "app" | "main" | "client" | "launcher" | "bin"
    ) && let Some(parent) = exe
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .filter(|n| {
            let l = n.to_ascii_lowercase();
            l != "bin" && l != "program files" && l != "program files (x86)"
        })
    {
        return parent.to_string();
    }
    stem
}

fn canonical_or_self(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Extract a Windows `C:\...\.exe` target path from a `.lnk` file and resolve it inside `prefix`.
pub fn extract_lnk_target_exe(lnk_path: &Path, prefix: &Path) -> Option<PathBuf> {
    let bytes = fs::read(lnk_path).ok()?;
    let drive_c = prefix.join("drive_c");

    // Try ASCII strings first, then UTF-16LE strings.
    for win_path in extract_windows_exe_paths_ascii(&bytes)
        .into_iter()
        .chain(extract_windows_exe_paths_utf16le(&bytes))
    {
        if let Some(resolved) = resolve_windows_path(&drive_c, &win_path)
            && resolved.is_file()
        {
            return Some(resolved);
        }
    }
    None
}

fn extract_windows_exe_paths_ascii(bytes: &[u8]) -> Vec<String> {
    let mut results = Vec::new();
    let mut cur = String::new();
    for &b in bytes {
        if (0x20..=0x7e).contains(&b) {
            cur.push(b as char);
        } else {
            collect_exe_matches(&cur, &mut results);
            cur.clear();
        }
    }
    collect_exe_matches(&cur, &mut results);
    results
}

fn extract_windows_exe_paths_utf16le(bytes: &[u8]) -> Vec<String> {
    let mut results = Vec::new();
    for offset in [0usize, 1usize] {
        let mut cur = String::new();
        let mut i = offset;
        while i + 1 < bytes.len() {
            let code = u16::from_le_bytes([bytes[i], bytes[i + 1]]);
            if (0x20..=0x7e).contains(&code) {
                cur.push(code as u8 as char);
            } else {
                collect_exe_matches(&cur, &mut results);
                cur.clear();
            }
            i += 2;
        }
        collect_exe_matches(&cur, &mut results);
    }
    results
}

fn collect_exe_matches(text: &str, out: &mut Vec<String>) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 7 <= bytes.len() {
        let is_c_drive =
            (bytes[i] == b'C' || bytes[i] == b'c') && bytes[i + 1] == b':' && bytes[i + 2] == b'\\';
        if is_c_drive {
            let rest = &text[i..];
            if let Some(end) = find_exe_end(rest) {
                let candidate = rest[..end].trim().to_string();
                if !out.contains(&candidate) {
                    out.push(candidate);
                }
                i += end;
                continue;
            }
        }
        i += 1;
    }
}

fn find_exe_end(s: &str) -> Option<usize> {
    let lower = s.to_ascii_lowercase();
    let pos = lower.find(".exe")?;
    Some(pos + 4)
}

/// Resolve `C:\Program Files\Foo\Bar.exe` case-insensitively under `<prefix>/drive_c`.
fn resolve_windows_path(drive_c: &Path, win_path: &str) -> Option<PathBuf> {
    let rel = win_path
        .strip_prefix("C:\\")
        .or_else(|| win_path.strip_prefix("c:\\"))?;
    let mut cur = drive_c.to_path_buf();
    for part in rel.split('\\').filter(|p| !p.is_empty()) {
        let exact = cur.join(part);
        if exact.exists() {
            cur = exact;
            continue;
        }
        let target_lower = part.to_ascii_lowercase();
        let matched = fs::read_dir(&cur).ok()?.flatten().find_map(|entry| {
            let name = entry.file_name();
            name.to_str()
                .filter(|n| n.to_ascii_lowercase() == target_lower)
                .map(|_| entry.path())
        })?;
        cur = matched;
    }
    Some(cur)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn slugify_handles_punctuation_and_spaces() {
        assert_eq!(slugify("Notepad++"), "notepad");
        assert_eq!(slugify("7-Zip File Manager"), "7-zip-file-manager");
        assert_eq!(slugify("   My  App! (64-bit)  "), "my-app-64-bit");
        assert_eq!(slugify("!!!"), "app");
    }

    #[test]
    fn formats_desktop_entry_with_proper_escaping() {
        let content = format_desktop_entry(
            "My Cool App",
            Path::new(
                "/home/alice/.local/share/conchy-winrun/prefix/drive_c/Program Files/My Cool App/app.exe",
            ),
        );
        assert!(content.contains("Name=My Cool App\n"));
        assert!(content.contains(
            "Exec=conchy-winrun --yes \"/home/alice/.local/share/conchy-winrun/prefix/drive_c/Program Files/My Cool App/app.exe\"\n"
        ));
        assert!(content.contains("X-Conchy-Winrun-Generated=true\n"));
    }

    #[test]
    fn detects_newly_installed_apps_and_filters_uninstallers() {
        let tmp = TempDir::new().unwrap();
        let prefix = tmp.path().join("prefix");
        let apps_dir = tmp.path().join("applications");

        // Pre-existing built-in Wine app + another app already present before install.
        let ie = prefix.join("drive_c/Program Files/Internet Explorer/iexplore.exe");
        let existing = prefix.join("drive_c/Program Files/OldApp/OldApp.exe");
        fs::create_dir_all(ie.parent().unwrap()).unwrap();
        fs::create_dir_all(existing.parent().unwrap()).unwrap();
        fs::write(&ie, b"MZ").unwrap();
        fs::write(&existing, b"MZ").unwrap();

        let before = PrefixSnapshot::capture(&prefix);

        // Simulate installer dropping a new app and an uninstaller.
        let new_exe = prefix.join("drive_c/Program Files/CoolTool/CoolTool.exe");
        let uninst = prefix.join("drive_c/Program Files/CoolTool/unins000.exe");
        fs::create_dir_all(new_exe.parent().unwrap()).unwrap();
        fs::write(&new_exe, b"MZ").unwrap();
        fs::write(&uninst, b"MZ").unwrap();

        let after = PrefixSnapshot::capture(&prefix);
        let generated = diff_and_generate(&before, &after, &prefix, &apps_dir).unwrap();

        assert_eq!(generated.len(), 1);
        assert_eq!(generated[0].name, "CoolTool");
        assert_eq!(generated[0].slug, "cooltool");
        assert_eq!(
            generated[0].desktop_path,
            apps_dir.join("conchy-winrun-cooltool.desktop")
        );
        let body = fs::read_to_string(&generated[0].desktop_path).unwrap();
        assert!(body.contains("Exec=conchy-winrun --yes \""));
        assert!(body.contains("CoolTool.exe"));
    }

    #[test]
    fn extracts_lnk_target_and_deduplicates_with_program_files() {
        let tmp = TempDir::new().unwrap();
        let prefix = tmp.path().join("prefix");
        let apps_dir = tmp.path().join("applications");
        let before = PrefixSnapshot::capture(&prefix);

        let exe = prefix.join("drive_c/Program Files (x86)/FooApp/foo.exe");
        let lnk =
            prefix.join("drive_c/ProgramData/Microsoft/Windows/Start Menu/Programs/Foo Studio.lnk");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::create_dir_all(lnk.parent().unwrap()).unwrap();
        fs::write(&exe, b"MZ").unwrap();
        // Minimal synthetic .lnk payload containing a UTF-16LE Windows target path.
        let target_u16: Vec<u8> = "C:\\Program Files (x86)\\FooApp\\foo.exe"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut lnk_bytes = vec![0x4c, 0x00, 0x00, 0x00];
        lnk_bytes.extend_from_slice(&target_u16);
        lnk_bytes.extend_from_slice(&[0x00, 0x00]);
        fs::write(&lnk, &lnk_bytes).unwrap();

        let after = PrefixSnapshot::capture(&prefix);
        let generated = diff_and_generate(&before, &after, &prefix, &apps_dir).unwrap();

        assert_eq!(generated.len(), 1);
        assert_eq!(generated[0].name, "Foo Studio");
        assert_eq!(generated[0].slug, "foo-studio");
    }
}
