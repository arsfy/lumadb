# LumaDB

<a href="https://github.com/arsfy/lumadb/releases/latest">
    <img alt="Release" src="https://img.shields.io/github/v/release/arsfy/lumadb?style=flat-square">
</a>
<a href="https://github.com/arsfy/lumadb/actions/workflows/ci.yml">
    <img alt="CI" src="https://img.shields.io/github/actions/workflow/status/arsfy/lumadb/ci.yml?branch=main&amp;style=flat-square&amp;label=CI">
</a>

[LumaDB](https://github.com/arsfy/lumadb) is a native desktop client for **PostgreSQL, MySQL, and SQLite**, built with Rust and [GPUI](https://github.com/zed-industries/gpui). Browse tables, write SQL, and review schema changes in one workspace on macOS, Windows, and Linux.

<img width="49.5%" alt="l1" src="https://github.com/user-attachments/assets/ae199d48-a297-4fa4-973c-e097e7cf47b3" />
<img width="49.5%" alt="l2" src="https://github.com/user-attachments/assets/74e84c08-87b3-4c8d-968d-48d823dea940" />

## Features

- **Connections** — Group connections and tables, configure SSL and timeouts, and test a connection before saving it. On macOS and Linux, you can also connect through an SSH tunnel using OpenSSH.
- **Quick Open** — Jump to a table, view, column, or saved query with `Cmd+P` on macOS or `Ctrl+P` on Windows and Linux. Search for a column name to find the tables that contain it.
- **Data grid** — Filter rows, sort by multiple columns, and hide fields you don't need. Open the Row Inspector to read a wide record vertically. Edit cells in place or stage changes to several rows in **Batch** mode.
- **SQL editor** — Write queries with autocomplete, custom snippets, multiple cursors, code folding, and bracket matching. Find and replace with regular expressions, format SQL, and jump to errors when the database reports a position.
- **Query execution** — Run a selection or the current statement, inspect execution plans, and switch between result sets. Use the transaction menu to commit or roll back changes. Search query history to revisit earlier runs.
- **Table designer** — Switch from **Data** to **Structure** to edit columns, indexes, foreign keys, unique constraints, and triggers. Unsaved edits appear in yellow. Review the generated SQL before applying changes.
- **Import and export** — Create a table from a CSV file or map its fields to an existing table. Export results as CSV or JSON, or open a SQL script in the editor for review.
- **Session recovery** — After an unexpected exit, choose whether to reopen your tabs and reconnect to the previous databases. Restored SQL drafts stay in the editor until you run them.

<img width="49.5%" alt="l3" src="https://github.com/user-attachments/assets/6adc762f-a17e-48cf-b33e-cd378ab5b859" />
<img width="49.5%" alt="l4" src="https://github.com/user-attachments/assets/d3065464-bb7e-422e-b151-53c1f982f3f9" />

### SQL Assistant

In **Settings → AI**, turn on **Enable AI** and enter your OpenAI-compatible endpoint and API key. Type a model ID or click **Fetch models** to choose a model that supports tool calling.

The configured endpoint receives your prompt and can request the selected SQL or current statement, its matching error, and schema metadata through read-only tools. The assistant cannot query table rows or execute SQL. You decide whether to insert or replace text in the editor and when to run it.

## Installation

Choose a build from [GitHub Releases](https://github.com/arsfy/lumadb/releases).

- **Stable** — [Latest stable release](https://github.com/arsfy/lumadb/releases/latest), tagged `vX.Y.Z`.
- **Preview** — Builds marked **Pre-release**, tagged `vX.Y.Z-preview.N` or `vX.Y.Z-rc.N`.

### macOS

Download the `.dmg` for Apple Silicon (`aarch64`) or Intel (`x86_64`). Open it and drag **LumaDB** to **Applications**.

### Windows

Run the x86_64 `-setup.exe` installer. For a portable installation, extract the `.zip` and launch `lumadb.exe`.

### Linux

Choose `x86_64` for Intel or AMD and `aarch64` for ARM64. Debian packages use `amd64` and `arm64`, respectively.

Run the commands for your chosen format from the download directory. Replace `0.1.0` with the version you downloaded.

```sh
# AppImage
version=0.1.0
app="LumaDB-$version-linux-$(uname -m).AppImage"
chmod +x "$app"
"./$app"
```

```sh
# Debian or Ubuntu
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

1. Click **+** next to **Connections** and choose a database engine.
2. Select a SQLite file or enter your server details. Click **Test Connection**, then save with **Connect after saving** enabled.
3. Double-click a table to browse its rows, or choose **New Query** and run `SELECT 1;` with `Cmd+Enter` on macOS or `Ctrl+Enter` on Windows and Linux.

LumaDB stores connection profiles, preferences, and saved queries in a local SQLCipher workspace. The key lives in your system credential store. The workspace is separate from the databases you connect to.

| Platform | Workspace directory |
| --- | --- |
| macOS | `~/Library/Application Support/LumaDB` |
| Windows | `%USERPROFILE%\.config\lumadb` |
| Linux | `~/.config/lumadb` |

## Updates

LumaDB checks GitHub for updates after launch and every six hours. In **Settings → About**, you can check manually, disable automatic checks, or switch between **Stable** and **Preview**. Switching back to Stable keeps your installed version until a newer stable build is available.

Downloads and restarts each require confirmation. LumaDB verifies the signed release manifest and checks the download size and SHA-256 hash. Finish active queries and resolve pending transactions and edits before restarting.

- **macOS, Windows portable, AppImage, and Linux archive** — LumaDB replaces the application and restarts. If the new version fails to start, the updater attempts to restore the previous version.
- **Windows installer and Debian package** — LumaDB opens the downloaded package in the system installer.

Local builds without a release verification key can check for updates. To upgrade one, rebuild from source or download a release manually.

## Building from source

### Requirements

- [Rust](https://rustup.rs) on the stable toolchain and Git.
- **macOS** — Xcode with the Metal toolchain. GPUI uses `xcrun metal` to compile shaders.
- **Windows** — Visual Studio Build Tools with the *Desktop development with C++* workload and Perl for the bundled OpenSSL build.
- **Linux** — On Debian or Ubuntu, install the build dependencies used by [CI](.github/workflows/ci.yml).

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

The executable is written to `target/release/lumadb` (`lumadb.exe` on Windows).

### Packages

Run the script for your platform from the repository root. Packages are written to `dist/`.

```sh
# macOS app, update ZIP, and disk image
scripts/bundle-macos.sh --dmg

# Linux archive, plus an AppImage with appimagetool and a .deb with dpkg-deb
scripts/package-linux.sh
```

```powershell
# Windows portable ZIP, plus an installer with Inno Setup 6
pwsh scripts/package-windows.ps1
```

### Development

The release tests require Python 3.11 or newer and OpenSSL 3. The integration tests use Docker and OpenSSH.

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python3 scripts/test_release.py

# Database and SSH integration tests with disposable Docker containers
bash scripts/test-drivers.sh --full
```

## Third-party notices

See [third-party notices](assets/THIRD-PARTY-NOTICES.txt) for the licenses of bundled assets.
