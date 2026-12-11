#!/bin/sh
set -eu

fail() {
  printf 'tiacore: %s\n' "$*" >&2
  exit 1
}

platform="$(uname -s)-$(uname -m)"
case "$platform" in
  Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
  Linux-aarch64|Linux-arm64) target=aarch64-unknown-linux-gnu ;;
  Darwin-arm64) target=aarch64-apple-darwin ;;
  Darwin-x86_64) target=x86_64-apple-darwin ;;
  *) fail "Unsupported platform: $platform" ;;
esac

repo=lucasacoutinho/tiacore
version=${TIACORE_VERSION:-}
if [ -z "$version" ]; then
  release=$(curl -fsSL "https://api.github.com/repos/$repo/releases/latest")
  version=$(printf '%s\n' "$release" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')
fi
version=${version#v}
case "$version" in
  ''|[!0-9]*|*[!0-9A-Za-z.+-]*) fail "Invalid or missing release version" ;;
esac

# An override points directly at the directory containing SHA256SUMS.txt.
base=${TIACORE_RELEASE_BASE_URL:-https://github.com/$repo/releases/download/v$version}
archive=tiacore-v$version-$target.tar.gz
install_dir=${TIACORE_INSTALL_DIR:-"$HOME/.local/bin"}
mkdir -p "$install_dir"
destination=$install_dir/tiacore
[ ! -d "$destination" ] || fail "$destination is a directory"

# Keep the temporary file on the destination filesystem for an atomic rename.
tmp=$(mktemp -d "$install_dir/.tiacore.XXXXXXXX")
trap 'rm -rf "$tmp"' 0
trap 'exit 1' HUP INT TERM
curl -fsSL "${base%/}/SHA256SUMS.txt" -o "$tmp/SHA256SUMS.txt"
expected=$(awk -v name="$archive" '
  NF == 2 && $2 == name { digest = $1; matches++ }
  END { if (matches != 1) exit 1; print digest }
' "$tmp/SHA256SUMS.txt") || fail "Expected one checksum for $archive"

curl -fsSL "${base%/}/$archive" -o "$tmp/$archive"
if command -v sha256sum >/dev/null 2>&1; then
  actual=$(sha256sum < "$tmp/$archive")
elif command -v shasum >/dev/null 2>&1; then
  actual=$(shasum -a 256 < "$tmp/$archive")
else
  fail "Install sha256sum or shasum to verify the archive"
fi
[ "${actual%% *}" = "$expected" ] || fail "SHA-256 mismatch for $archive"

tar -xOzf "$tmp/$archive" bin/tiacore > "$tmp/tiacore"
chmod 755 "$tmp/tiacore"
installed=$("$tmp/tiacore" --version)
[ "$installed" = "$version" ] || fail "Expected $version, got $installed"
mv -f "$tmp/tiacore" "$destination"
printf 'Installed tiacore %s to %s\n' "$installed" "$destination"
