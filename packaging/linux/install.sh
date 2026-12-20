#!/usr/bin/env bash
# Per-user install of Oniri on Linux: binary, icons, desktop entry and .oniri MIME association.
# Works from either a repository checkout or an extracted release tarball.
# Usage: ./install.sh [PREFIX]
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
prefix="${1:-$HOME/.local}"

if [ -x "$here/oniri" ] && [ -f "$here/oniri.png" ]; then
  bin="$here/oniri"
  icon="$here/oniri.png"
  mime_xml="$here/oniri-mime.xml"
  desktop_src="$here/oniri.desktop"
else
  root="$(cd "$here/../.." && pwd)"
  bin="$root/target/release/oniri-desktop"
  icon="$root/crates/oniri-desktop/assets/oniri_window_icon.png"
  mime_xml="$here/oniri-mime.xml"
  desktop_src="$here/oniri.desktop"
fi

[ -x "$bin" ] || { echo "Missing $bin - run: cargo build --release -p oniri-desktop" >&2; exit 1; }
[ -f "$icon" ] || { echo "Missing $icon" >&2; exit 1; }
[ -f "$mime_xml" ] || { echo "Missing $mime_xml" >&2; exit 1; }
[ -f "$desktop_src" ] || { echo "Missing $desktop_src" >&2; exit 1; }

# Remove stale symlinks from older manual installs so install(1) does not write through them.
rm -f "$prefix/bin/oniri"
install -Dm755 "$bin" "$prefix/bin/oniri"

for name in oniri application-x-oniri; do
  install -Dm644 "$icon" "$prefix/share/icons/hicolor/128x128/mimetypes/$name.png"
done
install -Dm644 "$icon" "$prefix/share/icons/hicolor/128x128/apps/oniri.png"

install -Dm644 "$mime_xml" "$prefix/share/mime/packages/oniri.xml"
# Absolute Exec so the entry works even when $prefix/bin is not on the launcher's PATH.
mkdir -p "$prefix/share/applications"
sed "s|^Exec=oniri |Exec=$prefix/bin/oniri |" "$desktop_src" > "$prefix/share/applications/oniri.desktop"

if command -v update-mime-database >/dev/null 2>&1; then
  update-mime-database "$prefix/share/mime" || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$prefix/share/applications" || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "$prefix/share/icons/hicolor" 2>/dev/null || true
fi
if command -v xdg-mime >/dev/null 2>&1; then
  xdg-mime default oniri.desktop application/x-oniri || true
fi

echo "Installed Oniri to $prefix/bin/oniri"
echo "Test with: xdg-mime query filetype some.oniri ; xdg-open some.oniri"
