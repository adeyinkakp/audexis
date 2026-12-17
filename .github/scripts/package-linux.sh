#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

case "$(uname -m)" in
  x86_64) arch=x64; deb_arch=amd64; machine='Advanced Micro Devices X86-64' ;;
  aarch64) arch=arm64; deb_arch=arm64; machine=AArch64 ;;
  *) echo "Unsupported Linux architecture" >&2; exit 1 ;;
esac
export LC_ALL=C
target="$(uname -m)-unknown-linux-gnu"
test "${1:-$target}" = "$target"
test "$(rustc -vV | sed -n 's/^host: //p')" = "$target"

cargo build --package audexis --release --locked
binary=target/release/audexis
readelf -h "$binary" | grep -F "Machine:" | grep -F "$machine"
desktop-file-validate apps/desktop/linux/audexis.desktop

mkdir -p target/packages
out="target/packages/audexis-$arch"
cargo deb --package audexis --no-build --output "$out.deb"
cargo generate-rpm -p apps/desktop -o "$out.rpm"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
portable="$stage/audexis-$arch"
mkdir -p "$portable"
install -m755 "$binary" "$portable/audexis"
install -m644 LICENSE apps/desktop/linux/audexis.desktop "$portable/"
install -m644 icons/audexis-iOS-Default-256@1x.png "$portable/audexis.png"
tar -C "$stage" -czf "$out.tar.gz" "audexis-$arch"

test "$(dpkg-deb -f "$out.deb" Architecture)" = "$deb_arch"
test "$(rpm -qp --qf '%{ARCH}' "$out.rpm")" = "$(uname -m)"
dpkg-deb -x "$out.deb" "$stage/deb"
mkdir "$stage/rpm"
rpm2cpio "$out.rpm" | (cd "$stage/rpm" && cpio -id --quiet)
for pkg in deb rpm; do
  root="$stage/$pkg/usr"
  test -x "$root/bin/audexis"
  readelf -h "$root/bin/audexis" | grep -F "Machine:" | grep -F "$machine"
  test -s "$root/share/applications/audexis.desktop"
  test -s "$root/share/icons/hicolor/256x256/apps/audexis.png"
done
tar -xOzf "$out.tar.gz" "audexis-$arch/audexis" | cmp - "$binary"
