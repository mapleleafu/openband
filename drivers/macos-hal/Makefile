BUNDLE := build/OpenBandMic.driver
MACOS_DIR := $(BUNDLE)/Contents/MacOS

.PHONY: all clean install uninstall

all: $(BUNDLE)

$(BUNDLE): OpenBandMic.c Info.plist
	@mkdir -p $(MACOS_DIR)
	clang -O2 -Wall -Wextra -bundle \
		-framework CoreAudio -framework CoreFoundation \
		-o $(MACOS_DIR)/OpenBandMic OpenBandMic.c
	cp Info.plist $(BUNDLE)/Contents/Info.plist
	codesign --force --deep --sign - $(BUNDLE)

install: all
	sudo rm -rf /Library/Audio/Plug-Ins/HAL/OpenBandMic.driver
	sudo cp -R $(BUNDLE) /Library/Audio/Plug-Ins/HAL/OpenBandMic.driver
	sudo killall coreaudiod || true

uninstall:
	sudo rm -rf /Library/Audio/Plug-Ins/HAL/OpenBandMic.driver
	sudo killall coreaudiod || true

clean:
	rm -rf build
