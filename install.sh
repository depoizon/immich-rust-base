#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# Immich Rust Base Installer (Zero-Data / Image Nol)
# Untuk Ubuntu / Debian / Proxmox LXC / VM (x86_64 atau kompilasi dari source)
# ==============================================================================

if [ "$(id -u)" -ne 0 ]; then
  echo "Jalankan installer ini sebagai root (contoh: sudo bash install.sh)"
  exit 1
fi

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
INSTALL_DIR="/opt/immich-rust"
DATA_DIR="${IMMICH_RUST_DATA:-/var/lib/immich-rust}"
LIB_DIR="${IMMICH_LIBRARY_ROOT:-/srv/immich-media/library}"
ARCH="$(uname -m)"

echo "==> [1/4] Membuat direktori sistem kosong (image nol)..."
mkdir -p "$INSTALL_DIR" "$DATA_DIR" "$LIB_DIR"
chmod 700 "$DATA_DIR"

echo "==> [2/4] Memeriksa helper media ringan (ffmpeg & libheif-examples)..."
if command -v apt-get >/dev/null 2>&1; then
  if ! command -v ffmpeg >/dev/null 2>&1 || ! command -v heif-convert >/dev/null 2>&1; then
    DEBIAN_FRONTEND=noninteractive apt-get update -qq || true
    DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends ca-certificates curl ffmpeg libheif-examples || true
  fi
fi

echo "==> [3/4] Memasang binary immich-server & bundle WebAssembly dist/..."
if [ "${1:-}" = "--build" ] || [ ! -f "$REPO_DIR/prebuilt/linux-x86_64/immich-server" ] || [ "$ARCH" != "x86_64" ]; then
  echo "    Mengompilasi dari source Rust untuk arsitektur $ARCH..."
  if ! command -v cargo >/dev/null 2>&1; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
    # shellcheck disable=SC1091
    source "$HOME/.cargo/env"
  fi
  if [ ! -f "$REPO_DIR/dist/index.html" ]; then
    rustup target add wasm32-unknown-unknown
    cargo install wasm-bindgen-cli --version 0.2.130 --locked
    (cd "$REPO_DIR" && cargo run -p immich-xtask -- build-web)
  fi
  (cd "$REPO_DIR" && cargo build --release -p immich-server)
  install -m 0755 "$REPO_DIR/target/release/immich-server" "$INSTALL_DIR/immich-server"
else
  install -m 0755 "$REPO_DIR/prebuilt/linux-x86_64/immich-server" "$INSTALL_DIR/immich-server"
fi

rm -rf "$INSTALL_DIR/dist"
cp -r "$REPO_DIR/dist" "$INSTALL_DIR/dist"

if [ ! -f /etc/immich-rust.env ]; then
  cp "$REPO_DIR/.env.example" /etc/immich-rust.env
  chmod 600 /etc/immich-rust.env
fi

echo "==> [4/4] Mengaktifkan service systemd immich-rust (port 2283)..."
install -m 0644 "$REPO_DIR/deploy/immich-rust.service" /etc/systemd/system/immich-rust.service
systemctl daemon-reload
systemctl enable --now immich-rust.service
sleep 1

echo ""
echo "=================================================================="
echo " Immich Rust berhasil terpasang (Base Kosong / Tanpa Data Media)"
echo "------------------------------------------------------------------"
echo " URL Web & Aplikasi Mobile : http://$(hostname -I 2>/dev/null | awk '{print $1}'):2283"
echo " Konfigurasi               : /etc/immich-rust.env"
echo " Database SQLite           : $DATA_DIR/immich.sqlite"
echo " Folder Media              : $LIB_DIR"
echo "------------------------------------------------------------------"
echo " Buka URL di browser atau aplikasi Immich iOS/Android untuk"
echo " mendaftarkan Akun Admin Pertama Anda."
echo "=================================================================="
