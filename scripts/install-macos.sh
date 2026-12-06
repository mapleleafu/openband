#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"

echo "==> Building OpenBand Rust daemon..."
cargo build --release --manifest-path "$ROOT_DIR/Cargo.toml"

echo "==> Building macOS virtual microphone driver (OpenBandMic.driver)..."
make -C "$ROOT_DIR/drivers/macos-hal"

echo "==> Building OpenBand.app menu bar app..."
make -C "$ROOT_DIR/apps/macos-menubar"

echo "==> Installing OpenBandMic.driver into /Library/Audio/Plug-Ins/HAL/ (requires sudo)..."
sudo rm -rf /Library/Audio/Plug-Ins/HAL/OpenBandMic.driver
sudo cp -R "$ROOT_DIR/drivers/macos-hal/build/OpenBandMic.driver" /Library/Audio/Plug-Ins/HAL/OpenBandMic.driver
sudo chown -R root:wheel /Library/Audio/Plug-Ins/HAL/OpenBandMic.driver

echo "==> Restarting CoreAudio daemon..."
sudo killall coreaudiod || true
sleep 2

echo "==> Copying OpenBand.app to /Applications..."
rm -rf /Applications/OpenBand.app
cp -R "$ROOT_DIR/apps/macos-menubar/build/OpenBand.app" /Applications/OpenBand.app

echo "==> Setting OpenBand Stereo Mic as default input..."
"$ROOT_DIR/target/release/openband" set-default-input || true

echo ""
echo "Done! Launch /Applications/OpenBand.app (it also auto-selects OpenBand Stereo Mic whenever your headphones connect)."
