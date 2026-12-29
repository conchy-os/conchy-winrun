# Conchy Winrun

Open Windows applications and installers from Conchy Files or the terminal. Winrun prefers Proton through `umu-run` and falls back to Wine. Applications share one prefix per user.

[Conchy OS](https://github.com/conchy-os/conchy-os) · [Files](https://github.com/conchy-os/conchy-files) · [Launcher](https://github.com/conchy-os/conchy-shell)

## Preview a launch

```sh
conchy-winrun --dry-run --json ./setup.exe
```

The preview resolves the backend, prefix and trust status without starting the Windows program. Check the [backend selection](src/backend.rs) if your preferred runtime is missing.

## Run an application

Double-click an `.exe` or `.msi` in Conchy Files. The desktop handler uses `conchy-winrun --gui` to show a confirmation dialog through the Conchy portal. Press Escape to cancel. The checkbox remembers approval for that file. If the dialog is unavailable, an untrusted file stays closed.

For a file you trust, use `conchy-winrun ./setup.exe` or `conchy-winrun ./setup.msi`. Pass application arguments after `--`. The first launch asks for confirmation. Choosing to remember a file ties the decision to its path and SHA-256 digest. A changed file triggers a new prompt.

A Wine prefix does **not** isolate an executable from your files. Only run software from a source you trust.

## Find installed apps

After an installer exits, Winrun scans for new applications and creates launcher entries. `--no-scan` skips this step. `conchy-winrun --scan-only` generates entries for the existing prefix without launching a Windows program.

| Data | Default path |
| --- | --- |
| Shared prefix | `~/.local/share/conchy-winrun/prefix` |
| Trust records | `~/.local/state/conchy-winrun/trusted.json` |
| Launcher entries | `~/.local/share/applications/conchy-winrun-*.desktop` |

Build with `cargo build --locked --release`. The [CLI tests](tests/cli.rs) use mock backends.
