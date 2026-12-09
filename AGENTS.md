# AGENTS.md — `conchy-winrun`

Guidance for AI coding agents and contributors working in `conchy-winrun`.

`conchy-winrun` is the Windows `.exe` / `.msi` launcher for **Conchy OS**: it acts as the default desktop MIME handler for Windows executables and installers, runs them in a shared per-user Wine/Proton prefix (preferring `umu-run`, falling back to `wine`), guards first-run execution with a per-file trust prompt, and automatically generates `.desktop` entries for newly installed Windows applications so they appear in `conchy-shell`.

---

## 1. Shared Conchy OS Rules

- **Rolling release**: no version numbers or versioned release tags; packages are date-built from `main`. (`Cargo.toml` keeps `version = "0.1.0"` only because Cargo requires one.)
- **Rust-only for our own code**: pure Rust; never add GTK, Qt, or other-language UI toolkits.
- **One utility = one task**: `conchy-winrun` handles launching Windows binaries, managing the shared per-user prefix path (Decision D5), first-run trust confirmation, and post-installer `.desktop` generation. File management belongs in `conchy-files`, launcher UI in `conchy-shell`, and `binfmt_misc` system registration in `conchy-system`.
- **Target distributions**: **Void Linux (`glibc` / `runit` / `xbps`)** first, **Arch Linux** second. Never assume `systemd`.
- **Git workflow**: single long-lived branch `main`; short-lived PR branches, deleted after merge. Do not run `git commit` or `git push` unless explicitly instructed.
- **Roadmap workflow**: tasks live in `../conchy-os/roadmap.json` (`6.2.1`, decisions `D5` and `D9`). Do not modify `../conchy-os` or sibling repositories unless explicitly tasked to do so.
- **Mandatory Rust verification gate** (zero warnings):
  ```sh
  cargo fmt --all -- --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  ```

---

## 2. Safety Rules

- **Never launch real Wine or Proton in automated tests.** Unit and CLI integration tests must always use isolated temporary XDG directories (`XDG_DATA_HOME`, `XDG_STATE_HOME`, `XDG_CONFIG_HOME`, `HOME`) and mock backend scripts on a controlled `PATH` (or `--dry-run`).
- **Never write to the host user's real directories** (`~/.local/share/conchy-winrun`, `~/.local/state/conchy-winrun`, `~/.local/share/applications`) during tests or verification runs.
- **First-run trust gate**: untrusted executables must never be executed silently unless the user explicitly confirmed the prompt or passed `--yes` / `--trust`. Trust entries bind canonical path + SHA-256 hash so modified files re-trigger confirmation.

---

## 3. Repository Layout

- `src/lib.rs` — library root exporting `backend`, `desktop`, `paths`, `trust`, and `runner`.
- `src/main.rs` — CLI entrypoint (`clap`), confirmation prompt handling, `--dry-run`, `--json`, `--yes`, `--trust`, `--scan-only`.
- `src/paths.rs` — XDG directory resolution (`$XDG_DATA_HOME/conchy-winrun/prefix`, `$XDG_STATE_HOME/conchy-winrun/trusted.json`, `$XDG_DATA_HOME/applications`).
- `src/backend.rs` — backend detection (`umu-run` preferred over `wine`), `.exe` vs `.msi` command construction, environment setup (`WINEPREFIX`, `GAMEID`).
- `src/trust.rs` — SHA-256 hashing and persistent trust store (`trusted.json`).
- `src/desktop.rs` — prefix snapshot before/after launch (`Program Files`, `Program Files (x86)`, Start Menu `.lnk`/`.exe`), filtering of uninstallers/helpers, and `.desktop` generation (`conchy-winrun-<slug>.desktop`).
- `src/runner.rs` — high-level orchestration connecting paths, backend, trust gate, execution, and post-launch desktop generation.
- `resources/conchy-winrun.desktop` — freedesktop MIME handler for Windows `.exe` and `.msi` files.
- `tests/cli.rs` — end-to-end CLI integration tests in isolated temp XDG directories with fake backends.

### Conventions

- **Comment language: English.**
- Keep core logic in pure, testable functions taking explicit paths/environments rather than reading global host state directly.
