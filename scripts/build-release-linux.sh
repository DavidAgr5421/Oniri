#!/usr/bin/env bash
# Builds a portable Linux x64 release tarball in release-artifacts/.
# Usage: ./scripts/build-release-linux.sh [--version <v>] [--skip-tests] [--skip-build]
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

version=""
skip_tests=0
skip_build=0

while [ $# -gt 0 ]; do
  case "$1" in
    --version)
      version="${2:-}"
      shift 2
      ;;
    --skip-tests)
      skip_tests=1
      shift
      ;;
    --skip-build)
      skip_build=1
      shift
      ;;
    *)
      echo "Unknown option: $1" >&2
      echo "Usage: $0 [--version <v>] [--skip-tests] [--skip-build]" >&2
      exit 2
      ;;
  esac
done

if [ -z "$version" ]; then
  version="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' crates/oniri-desktop/Cargo.toml | head -n 1)"
fi
if [ -z "$version" ]; then
  echo "Could not read version from crates/oniri-desktop/Cargo.toml" >&2
  exit 1
fi
version="${version#v}"
version="${version#V}"

echo "== Oniri Linux Release Build v$version =="

if [ "$skip_tests" -eq 0 ]; then
  echo "-> Running cargo test --workspace..."
  cargo test --workspace
fi

if [ "$skip_build" -eq 0 ]; then
  echo "-> Building cargo build --release -p oniri-desktop..."
  cargo build --release -p oniri-desktop
fi

bin="target/release/oniri-desktop"
[ -x "$bin" ] || { echo "Missing $bin" >&2; exit 1; }

out_dir="$root/release-artifacts"
pkg_name="Oniri-${version}-linux-x64"
stage="$out_dir/$pkg_name"
tarball="$out_dir/${pkg_name}.tar.gz"

rm -rf "$stage" "$tarball"
mkdir -p "$stage"

install -m755 "$bin" "$stage/oniri"
install -m755 "packaging/linux/install.sh" "$stage/install.sh"
install -m755 "packaging/linux/uninstall.sh" "$stage/uninstall.sh"
install -m644 "packaging/linux/oniri.desktop" "$stage/oniri.desktop"
install -m644 "packaging/linux/oniri-mime.xml" "$stage/oniri-mime.xml"
install -m644 "crates/oniri-desktop/assets/oniri_window_icon.png" "$stage/oniri.png"
install -m644 "README_MCP.md" "$stage/README_MCP.md"

tar -C "$out_dir" -czf "$tarball" "$pkg_name"
rm -rf "$stage"

echo "-> Created: $tarball"

(
  cd "$out_dir"
  rm -f SHA256SUMS.txt
  sha256sum Oniri-* > SHA256SUMS.txt
)
echo "-> Checksums saved to: $out_dir/SHA256SUMS.txt"
