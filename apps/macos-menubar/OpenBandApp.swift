import Cocoa

class OpenBandAppDelegate: NSObject, NSApplicationDelegate {
    var statusItem: NSStatusItem!
    var statusMenuItem: NSMenuItem!
    var toggleMenuItem: NSMenuItem!
    var autoModeItem: NSMenuItem!
    var warmModeItem: NSMenuItem!
    var autoInputItem: NSMenuItem!

    var daemonProcess: Process?
    var stdoutPipe: Pipe?
    var isEnabled = true
    var mode: String = "warm" // "warm" (default: zero cutout during calls) or "auto"
    var autoSelectDefaultInput = true

    func applicationDidFinishLaunching(_ notification: Notification) {
        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        updateIcon(state: "SEARCHING")

        let menu = NSMenu()

        statusMenuItem = NSMenuItem(title: "Status: Starting...", action: nil, keyEquivalent: "")
        statusMenuItem.isEnabled = false
        menu.addItem(statusMenuItem)

        menu.addItem(NSMenuItem.separator())

        toggleMenuItem = NSMenuItem(title: "Pause OpenBand", action: #selector(toggleEnabled), keyEquivalent: "p")
        toggleMenuItem.target = self
        menu.addItem(toggleMenuItem)

        menu.addItem(NSMenuItem.separator())

        let modeHeader = NSMenuItem(title: "Mic Mode", action: nil, keyEquivalent: "")
        modeHeader.isEnabled = false
        menu.addItem(modeHeader)

        warmModeItem = NSMenuItem(title: "Keep Warm (recommended — zero music cutouts)", action: #selector(selectWarmMode), keyEquivalent: "")
        warmModeItem.target = self
        warmModeItem.state = .on
        menu.addItem(warmModeItem)

        autoModeItem = NSMenuItem(title: "Auto (activate only when recording)", action: #selector(selectAutoMode), keyEquivalent: "")
        autoModeItem.target = self
        autoModeItem.state = .off
        menu.addItem(autoModeItem)

        menu.addItem(NSMenuItem.separator())

        autoInputItem = NSMenuItem(title: "Auto-Select as Default Input", action: #selector(toggleAutoInput), keyEquivalent: "")
        autoInputItem.target = self
        autoInputItem.state = .on
        menu.addItem(autoInputItem)

        let setNowItem = NSMenuItem(title: "Set as Default Input Now", action: #selector(setDefaultInputNow), keyEquivalent: "")
        setNowItem.target = self
        menu.addItem(setNowItem)

        let soundItem = NSMenuItem(title: "Open Sound Settings...", action: #selector(openSoundSettings), keyEquivalent: ",")
        soundItem.target = self
        menu.addItem(soundItem)

        let quitItem = NSMenuItem(title: "Quit OpenBand", action: #selector(quitApp), keyEquivalent: "q")
        quitItem.target = self
        menu.addItem(quitItem)

        statusItem.menu = menu
        startDaemon()
    }

    func daemonPath() -> String {
        let bundled = Bundle.main.bundlePath + "/Contents/MacOS/openband-daemon"
        if FileManager.default.isExecutableFile(atPath: bundled) {
            return bundled
        }
        let devPath = NSHomeDirectory() + "/dev/openband/target/release/openband"
        return devPath
    }

    func updateIcon(state: String) {
        DispatchQueue.main.async {
            guard let btn = self.statusItem.button else { return }
            let symbolName: String
            switch state {
            case "STREAMING":
                symbolName = "mic.circle.fill"
            case "STANDBY":
                symbolName = "headphones"
            case "PAUSED":
                symbolName = "pause.circle"
            default:
                symbolName = "dot.radiowaves.left.and.right"
            }
            if let img = NSImage(systemSymbolName: symbolName, accessibilityDescription: "OpenBand") {
                img.isTemplate = true
                btn.image = img
                btn.title = ""
            } else {
                btn.title = state == "STREAMING" ? "OB●" : "OB"
            }
        }
    }

    func startDaemon() {
        stopDaemon()
        guard isEnabled else {
            statusMenuItem.title = "Status: Paused"
            updateIcon(state: "PAUSED")
            return
        }

        let path = daemonPath()
        guard FileManager.default.isExecutableFile(atPath: path) else {
            statusMenuItem.title = "Error: openband daemon not found"
            return
        }

        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: path)
        var args = ["run", "--mode", mode]
        if !autoSelectDefaultInput {
            args.append("--no-auto-input")
        }
        proc.arguments = args

        let pipe = Pipe()
        proc.standardOutput = pipe
        proc.standardError = pipe
        stdoutPipe = pipe

        pipe.fileHandleForReading.readabilityHandler = { [weak self] fh in
            let data = fh.availableData
            guard !data.isEmpty, let text = String(data: data, encoding: .utf8) else { return }
            for line in text.split(separator: "\n").map(String.init) {
                self?.handleDaemonLine(line)
            }
        }

        proc.terminationHandler = { [weak self] _ in
            DispatchQueue.main.async {
                guard let self = self else { return }
                if self.isEnabled {
                    self.statusMenuItem.title = "Status: Stopped (check driver install)"
                    self.updateIcon(state: "PAUSED")
                }
            }
        }

        do {
            try proc.run()
            daemonProcess = proc
            statusMenuItem.title = "Status: Searching for headphones..."
            updateIcon(state: "SEARCHING")
        } catch {
            statusMenuItem.title = "Error launching daemon"
        }
    }

    func handleDaemonLine(_ line: String) {
        DispatchQueue.main.async {
            if line.hasPrefix("STATUS:STREAMING:") {
                let rest = line.dropFirst("STATUS:STREAMING:".count)
                let dev = rest.split(separator: ":").first.map(String.init) ?? "Headphones"
                self.statusMenuItem.title = "\(dev) · Mic Active (Stereo Kept)"
                self.updateIcon(state: "STREAMING")
            } else if line.hasPrefix("STATUS:STANDBY:") {
                let dev = String(line.dropFirst("STATUS:STANDBY:".count))
                self.statusMenuItem.title = "\(dev) · Ready (Stereo)"
                self.updateIcon(state: "STANDBY")
            } else if line.hasPrefix("STATUS:CONNECTING:") {
                let rest = line.dropFirst("STATUS:CONNECTING:".count)
                let dev = rest.split(separator: ":").first.map(String.init) ?? "Headphones"
                self.statusMenuItem.title = "Connecting to \(dev)..."
                self.updateIcon(state: "SEARCHING")
            } else if line.hasPrefix("STATUS:SEARCHING") {
                self.statusMenuItem.title = "Searching for AMA headphones..."
                self.updateIcon(state: "SEARCHING")
            } else if line.contains("driver not found") {
                self.statusMenuItem.title = "Driver missing: run install-macos.sh"
                self.updateIcon(state: "PAUSED")
            }
        }
    }

    func stopDaemon() {
        stdoutPipe?.fileHandleForReading.readabilityHandler = nil
        if let proc = daemonProcess, proc.isRunning {
            proc.terminate()
            proc.waitUntilExit()
        }
        daemonProcess = nil
        stdoutPipe = nil
    }

    @objc func toggleEnabled() {
        isEnabled.toggle()
        toggleMenuItem.title = isEnabled ? "Pause OpenBand" : "Resume OpenBand"
        if isEnabled {
            startDaemon()
        } else {
            stopDaemon()
            statusMenuItem.title = "Status: Paused"
            updateIcon(state: "PAUSED")
        }
    }

    @objc func selectAutoMode() {
        mode = "auto"
        autoModeItem.state = .on
        warmModeItem.state = .off
        if isEnabled { startDaemon() }
    }

    @objc func selectWarmMode() {
        mode = "warm"
        autoModeItem.state = .off
        warmModeItem.state = .on
        if isEnabled { startDaemon() }
    }

    @objc func toggleAutoInput() {
        autoSelectDefaultInput.toggle()
        autoInputItem.state = autoSelectDefaultInput ? .on : .off
        if isEnabled { startDaemon() }
    }

    @objc func setDefaultInputNow() {
        let path = daemonPath()
        guard FileManager.default.isExecutableFile(atPath: path) else { return }
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: path)
        proc.arguments = ["set-default-input"]
        try? proc.run()
    }

    @objc func openSoundSettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.Sound-Settings.extension") {
            NSWorkspace.shared.open(url)
        }
    }

    @objc func quitApp() {
        stopDaemon()
        NSApplication.shared.terminate(nil)
    }

    func applicationWillTerminate(_ notification: Notification) {
        stopDaemon()
    }
}

let app = NSApplication.shared
let delegate = OpenBandAppDelegate()
app.delegate = delegate
app.setActivationPolicy(.accessory)
app.run()
