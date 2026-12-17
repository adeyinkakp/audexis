#!/usr/bin/env bash
set -euo pipefail
trap 'echo "Linux packaging failed at line $LINENO (exit $?): $BASH_COMMAND" >&2' ERR
cd "$(dirname "$0")/../.."
export LC_ALL=C

expect() {
  printf '%s: %s\n' "$1" "$3"
  if [[ "$2" != "$3" ]]; then
    printf 'Expected %s for %s, got %s\n' "$2" "$1" "$3" >&2
    exit 1
  fi
}

check_binary() {
  local header actual
  if [[ ! -x "$1" ]]; then
    echo "Missing or non-executable binary: $1" >&2
    exit 1
  fi
  header=$(readelf -h "$1")
  actual=$(sed -n 's/^[[:space:]]*Machine:[[:space:]]*//p' <<< "$header")
  expect "$1 ELF machine" "$machine" "$actual"
}

cpu=$(uname -m)
case "$cpu" in
  x86_64) arch=x64; deb_arch=amd64; machine='Advanced Micro Devices X86-64' ;;
  aarch64) arch=arm64; deb_arch=arm64; machine=AArch64 ;;
  *) echo "Unsupported Linux architecture: $cpu" >&2; exit 1 ;;
esac
target="${1:-$cpu-unknown-linux-gnu}"
expect "Runner target" "$target" "$cpu-unknown-linux-gnu"
host=$(rustc -vV | sed -n 's/^host: //p')
expect "Rust host" "$target" "$host"

cargo build --package audexis --release --locked --target "$target"
binary="target/$target/release/audexis"
check_binary "$binary"
desktop-file-validate apps/desktop/linux/audexis.desktop

mkdir -p target/packages
out="target/packages/audexis-$arch"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

echo "Building $out.deb"
cargo deb --package audexis --target "$target" --no-build --output "$out.deb"
actual=$(dpkg-deb --field "$out.deb" Architecture)
expect "$out.deb architecture" "$deb_arch" "$actual"
dpkg-deb -x "$out.deb" "$stage/deb"

echo "Building $out.rpm"
cargo generate-rpm -p apps/desktop --target "$target" --arch "$cpu" -o "$out.rpm"
actual=$(rpm -qp --queryformat '%{ARCH}' "$out.rpm")
expect "$out.rpm architecture" "$cpu" "$actual"
mkdir "$stage/rpm"
echo "Extracting $out.rpm for verification"
bsdtar -xvf "$out.rpm" -C "$stage/rpm"

for pkg in deb rpm; do
  root="$stage/$pkg/usr"
  check_binary "$root/bin/audexis"
  for asset in share/applications/audexis.desktop share/icons/hicolor/256x256/apps/audexis.png; do
    if [[ ! -s "$root/$asset" ]]; then
      echo "Missing or empty /usr/$asset in $out.$pkg" >&2
      exit 1
    fi
  done
done

echo "Building $out.tar.gz"
portable="$stage/audexis-$arch"
mkdir -p "$portable"
install -m755 "$binary" "$portable/audexis"
install -m644 LICENSE apps/desktop/linux/audexis.desktop "$portable/"
install -m644 icons/audexis-iOS-Default-256@1x.png "$portable/audexis.png"
tar -C "$stage" -czf "$out.tar.gz" "audexis-$arch"
tar -xOzf "$out.tar.gz" "audexis-$arch/audexis" | cmp - "$binary"
echo "Verified all three Linux packages for $target"
