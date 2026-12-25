#!/usr/bin/env bash
# Builds Linux packages of LumaDB into dist/:
#   LumaDB-<version>-linux-<arch>.tar.gz   always
#   LumaDB-<version>-linux-<arch>.AppImage when `appimagetool` is on PATH
#   lumadb_<version>_<debarch>.deb         when `dpkg-deb` is on PATH
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(uname -m)
cargo build --locked --release -p lumadb
binary=target/release/lumadb
mkdir -p dist

# Plain archive.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
stage=$work/lumadb-$version
mkdir -p "$stage"
cp "$binary" "$stage/lumadb"
cp packaging/linux/lumadb.desktop assets/icon.png assets/THIRD-PARTY-NOTICES.txt "$stage/"
tar -C "$(dirname "$stage")" -czf "dist/LumaDB-$version-linux-$arch.tar.gz" "lumadb-$version"

# AppImage.
if command -v appimagetool >/dev/null; then
  appdir=$work/LumaDB.AppDir
  mkdir -p "$appdir/usr/bin"
  cp "$binary" "$appdir/usr/bin/lumadb"
  cp packaging/linux/lumadb.desktop "$appdir/lumadb.desktop"
  cp assets/icon.png "$appdir/lumadb.png"
  cp assets/THIRD-PARTY-NOTICES.txt "$appdir/"
  cat > "$appdir/AppRun" <<'RUN'
#!/bin/sh
exec "$(dirname "$(readlink -f "$0")")/usr/bin/lumadb" "$@"
RUN
  chmod +x "$appdir/AppRun"
  ARCH=$arch appimagetool "$appdir" "dist/LumaDB-$version-linux-$arch.AppImage"
fi

# Debian package.
if command -v dpkg-deb >/dev/null; then
  case "$arch" in x86_64) debarch=amd64 ;; aarch64) debarch=arm64 ;; *) debarch=$arch ;; esac
  root=$work/lumadb_$version
  deb_version=${version/-/\~}
  mkdir -p "$root/DEBIAN" "$root/usr/bin" "$root/usr/share/applications" "$root/usr/share/icons/hicolor/1024x1024/apps"
  mkdir -p "$root/usr/share/doc/lumadb"
  cp assets/THIRD-PARTY-NOTICES.txt "$root/usr/share/doc/lumadb/"
  cp "$binary" "$root/usr/bin/lumadb"
  cp packaging/linux/lumadb.desktop "$root/usr/share/applications/lumadb.desktop"
  cp assets/icon.png "$root/usr/share/icons/hicolor/1024x1024/apps/lumadb.png"
  cat > "$root/DEBIAN/control" <<CONTROL
Package: lumadb
Version: $deb_version
Section: devel
Priority: optional
Architecture: $debarch
Depends: libssl3, libdbus-1-3, libfontconfig1, libxkbcommon0, libxkbcommon-x11-0, libvulkan1, libwayland-client0, libsecret-1-0
Maintainer: LumaDB <arsfy@users.noreply.github.com>
Description: Desktop database client for SQLite, MySQL and PostgreSQL
CONTROL
  # The file name keeps the release version: GitHub renames `~` in uploaded assets.
  dpkg-deb --build --root-owner-group "$root" "dist/lumadb_${version}_${debarch}.deb"
fi
ls -1 dist
