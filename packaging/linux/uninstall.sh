#!/usr/bin/env bash
# Per-user uninstall of Oniri on Linux.
# Usage: ./uninstall.sh [PREFIX]
set -euo pipefail

prefix="${1:-$HOME/.local}"

rm -f \
  "$prefix/bin/oniri" \
  "$prefix/share/applications/oniri.desktop" \
  "$prefix/share/mime/packages/oniri.xml" \
  "$prefix/share/icons/hicolor/128x128/apps/oniri.png" \
  "$prefix/share/icons/hicolor/128x128/mimetypes/oniri.png" \
  "$prefix/share/icons/hicolor/128x128/mimetypes/application-x-oniri.png"

if command -v update-mime-database >/dev/null 2>&1 && [ -d "$prefix/share/mime" ]; then
  update-mime-database "$prefix/share/mime" || true
fi
if command -v update-desktop-database >/dev/null 2>&1 && [ -d "$prefix/share/applications" ]; then
  update-desktop-database "$prefix/share/applications" || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1 && [ -d "$prefix/share/icons/hicolor" ]; then
  gtk-update-icon-cache -f -t "$prefix/share/icons/hicolor" 2>/dev/null || true
fi

echo "Uninstalled Oniri from $prefix"
