# LumaDB

<a href="https://github.com/arsfy/lumadb/releases/latest">
    <img alt="Release" src="https://img.shields.io/github/v/release/arsfy/lumadb?style=flat-square">
</a>
<a href="https://github.com/arsfy/lumadb/actions/workflows/ci.yml">
    <img alt="CI" src="https://img.shields.io/github/actions/workflow/status/arsfy/lumadb/ci.yml?branch=main&amp;style=flat-square&amp;label=CI">
</a>

A native, lightweight desktop client for **PostgreSQL, MySQL, and SQLite**, built with Rust and [GPUI](https://github.com/zed-industries/gpui) for macOS, Windows, and Linux.

*The installation package is about 16–22 MB, and the executable after installation is 30–45 MB.*

<img width="49%" alt="l1" src="https://github.com/user-attachments/assets/ae199d48-a297-4fa4-973c-e097e7cf47b3" />
<img width="49%" alt="l2" src="https://github.com/user-attachments/assets/74e84c08-87b3-4c8d-968d-48d823dea940" />

## Features

- **Connections** — Group connections and tables, configure SSL and timeouts, test before saving, and connect via OpenSSH tunnels (macOS/Linux).
- **Quick Open** — Jump to tables, views, columns, or saved queries (`Cmd+P` / `Ctrl+P`).
- **Data grid** — Filter, multi-column sort, hide columns, inspect records vertically in Row Inspector, and edit inline or in **Batch** mode.
- **SQL editor** — Autocomplete, snippets, multi-cursor, code folding, regex find/replace, formatting, and jump-to-error.
- **Query execution** — Run statements or selections, inspect execution plans, switch result sets, manage transactions, and search history.
- **Table designer** — Edit columns, indexes, foreign keys, constraints, and triggers in **Structure** view, with a SQL preview before applying.
- **Import & export** — Import CSV into new or existing tables; export results as CSV, JSON, or SQL.
- **Session recovery** — Reopen tabs, restore SQL drafts, and reconnect after an unexpected exit.

<img width="49%" alt="l3" src="https://github.com/user-attachments/assets/6adc762f-a17e-48cf-b33e-cd378ab5b859" />
<img width="49%" alt="l4" src="https://github.com/user-attachments/assets/d3065464-bb7e-422e-b151-53c1f982f3f9" />

### SQL Assistant

Configure any OpenAI-compatible endpoint with tool-calling support in **Settings → AI**.

- Uses read-only tools for current SQL, error messages, and schema metadata.
- Edits the selection or current statement in place, with **Follow up** and **Undo**.
- Cannot query table rows or execute SQL.

## Installation

Download from [GitHub Releases](https://github.com/arsfy/lumadb/releases) — [latest stable](https://github.com/arsfy/lumadb/releases/latest) (`vX.Y.Z`) or pre-release (`vX.Y.Z-preview.N`, `vX.Y.Z-rc.N`).

- **macOS** — Open the `.dmg` (`aarch64` or `x86_64`) and drag **LumaDB** to **Applications**.
- **Windows** — Run the `x86_64` `-setup.exe` installer, or extract the portable `.zip` and launch `lumadb.exe`.
- **Linux** — Available as AppImage, `.deb` (`amd64`/`arm64`), or `.tar.gz` (`x86_64`/`aarch64`). Replace `0.1.0` with your downloaded version:

```sh
# AppImage
version=0.1.0
app="LumaDB-$version-linux-$(uname -m).AppImage"
chmod +x "$app"
"./$app"
```

```sh
# Debian / Ubuntu
version=0.1.0
sudo apt install "./lumadb_${version}_$(dpkg --print-architecture).deb"
```

```sh
# Standalone archive
version=0.1.0
tar -xzf "LumaDB-$version-linux-$(uname -m).tar.gz"
"./lumadb-$version/lumadb"
```

### Usage

1. Click **+** next to **Connections**, pick an engine, and enter your connection details.
2. Test and save the connection.
3. Double-click a table to browse rows, or open **New Query** and run SQL with `Cmd+Enter` / `Ctrl+Enter`.

Connection profiles, preferences, and saved queries are stored in a local encrypted SQLCipher workspace, with its key in your OS credential store:

| Platform | Workspace directory |
| --- | --- |
| macOS | `~/Library/Application Support/LumaDB` |
| Windows | `%USERPROFILE%\.config\lumadb` |
| Linux | `~/.config/lumadb` |

## Updates

LumaDB checks GitHub Releases automatically. Manage checks or switch between **Stable** and **Preview** in **Settings → About**.

- Updates require confirmation before downloading and restarting, and verify the signed manifest, file size, and SHA-256 hash.
- **macOS, Windows portable, AppImage, and Linux archive** update in place with automatic rollback if launch fails.
- **Windows installer and `.deb`** open in the system installer.
- Local builds without a release verification key can check for updates, but must be upgraded manually.

## Building from source

### Requirements

- Stable [Rust](https://rustup.rs) and Git
- **macOS** — Xcode with the Metal toolchain (`xcrun metal`)
- **Windows** — Visual Studio Build Tools (*Desktop development with C++*) and Perl (for OpenSSL)
- **Linux (Debian/Ubuntu)** — [CI](.github/workflows/ci.yml) build dependencies:

  ```sh
  sudo apt-get update
  sudo apt-get install -y \
    libssl-dev libvulkan-dev libx11-xcb-dev build-essential pkg-config \
    libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-dev \
    libxcb-shape0-dev libxcb-xfixes0-dev libxcb-randr0-dev libxcb-xinput-dev \
    libegl1-mesa-dev libgles2-mesa-dev libglib2.0-dev libfontconfig-dev libdbus-1-dev
  ```

### Build and run

```sh
git clone https://github.com/arsfy/lumadb.git
cd lumadb
cargo run --locked --release
```

Outputs `target/release/lumadb` (`lumadb.exe` on Windows).

### Packages

Run from the repository root; packages are written to `dist/`.

```sh
# macOS (.app, update ZIP, .dmg)
scripts/bundle-macos.sh --dmg

# Linux (.tar.gz, AppImage with appimagetool, .deb with dpkg-deb)
scripts/package-linux.sh
```

```powershell
# Windows (portable ZIP, installer with Inno Setup 6)
pwsh scripts/package-windows.ps1
```

### Development

Release tests require Python 3.11+ and OpenSSL 3; integration tests require Docker and OpenSSH.

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python3 scripts/test_release.py

# Database & SSH integration tests (disposable Docker containers)
bash scripts/test-drivers.sh --full
```

## Third-party notices

See [third-party notices](assets/THIRD-PARTY-NOTICES.txt) for bundled asset licenses.
