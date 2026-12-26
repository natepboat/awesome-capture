// Tells whether the windows of other programs show above an app in full screen.
// Usage: check-full-screen NAME=PROCESS_ID...
// Fails if one of them does not.
import AppKit

final class FullScreenApp: NSObject, NSApplicationDelegate, NSWindowDelegate {
    private var window: NSWindow?

    func applicationDidFinishLaunching(_ notification: Notification) {
        let window = NSWindow(
            contentRect: NSRect(x: 100, y: 100, width: 600, height: 400),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false)
        window.collectionBehavior = [.fullScreenPrimary]
        window.delegate = self
        window.makeKeyAndOrderFront(nil)
        self.window = window
        NSApp.activate(ignoringOtherApps: true)
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) {
            window.toggleFullScreen(nil)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 20) {
            print("The full screen did not open, so nothing was checked.")
            exit(2)
        }
    }

    func windowDidEnterFullScreen(_ notification: Notification) {
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) {
            self.report()
        }
    }

    private func report() {
        guard let window = window, window.isOnActiveSpace else {
            print("The full screen is not the current desktop, so nothing was checked.")
            exit(2)
        }
        // From front to back, only what is on the current desktop.
        let list =
            CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID)
            as? [[String: Any]] ?? []
        let own = list.firstIndex {
            ($0[kCGWindowNumber as String] as? Int) == window.windowNumber
        }
        var fine = true
        for argument in CommandLine.arguments.dropFirst() {
            let parts = argument.split(separator: "=").map(String.init)
            guard parts.count == 2, let process = Int(parts[1]) else {
                print("\(argument): not understood")
                fine = false
                continue
            }
            let place = list.firstIndex {
                ($0[kCGWindowOwnerPID as String] as? Int) == process
            }
            if let place = place, let own = own, place < own {
                print("\(parts[0]): shown above the full screen")
            } else {
                print("\(parts[0]): NOT shown")
                fine = false
            }
        }
        exit(fine ? 0 : 1)
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.regular)
let delegate = FullScreenApp()
app.delegate = delegate
app.run()
