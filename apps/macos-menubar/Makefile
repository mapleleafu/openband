APP := build/OpenBand.app
MACOS_DIR := $(APP)/Contents/MacOS
FW_DIR := $(APP)/Contents/Frameworks
DAEMON_BIN := ../../target/release/openband
OPUS_DYLIB := $(shell ls /opt/homebrew/lib/libopus.0.dylib /usr/local/lib/libopus.0.dylib 2>/dev/null | head -n 1)

.PHONY: all clean

all: $(APP)

$(APP): OpenBandApp.swift Info.plist $(DAEMON_BIN)
	@mkdir -p $(MACOS_DIR) $(FW_DIR)
	swiftc -O -module-cache-path /tmp/swift-modcache -framework Cocoa \
		-o $(MACOS_DIR)/OpenBand OpenBandApp.swift
	cp $(DAEMON_BIN) $(MACOS_DIR)/openband-daemon
	cp Info.plist $(APP)/Contents/Info.plist
	@if [ -n "$(OPUS_DYLIB)" ]; then rm -f "$(FW_DIR)/libopus.0.dylib" && cp "$(OPUS_DYLIB)" "$(FW_DIR)/libopus.0.dylib" && chmod 644 "$(FW_DIR)/libopus.0.dylib"; fi
	codesign --force --deep --sign - $(APP)

clean:
	rm -rf build
