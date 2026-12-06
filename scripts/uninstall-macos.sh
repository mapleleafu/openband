#!/usr/bin/env bash
set -euo pipefail

echo "==> Stopping OpenBand..."
pkill -f "OpenBand.app/Contents/MacOS/OpenBand" || true
pkill -f "openband-daemon" || true

echo "==> Removing OpenBandMic.driver (requires sudo)..."
sudo rm -rf /Library/Audio/Plug-Ins/HAL/OpenBandMic.driver
sudo killall coreaudiod || true

echo "==> Removing /Applications/OpenBand.app..."
rm -rf /Applications/OpenBand.app

echo "Uninstalled OpenBand."
