// Opens a window that should show above full screen, in one of several ways.
import AppKit

let way = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "nothing"

final class KeyPanel: NSPanel {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }
}

final class Ways: NSObject, NSApplicationDelegate {
    private var window: NSWindow?
    private let everywhere: NSWindow.CollectionBehavior = [
        .canJoinAllSpaces, .fullScreenAuxiliary,
    ]

    func applicationDidFinishLaunching(_ notification: Notification) {
        let place = NSRect(x: 150, y: 150, width: 300, height: 200)
        let style: NSWindow.StyleMask = [.titled, .closable, .miniaturizable, .resizable]
        let window: NSWindow
        if way == "panel" {
            window = NSPanel(
                contentRect: place, styleMask: style.union(.nonactivatingPanel),
                backing: .buffered, defer: false)
            window.hidesOnDeactivate = false
        } else {
            window = NSWindow(
                contentRect: place, styleMask: style, backing: .buffered, defer: false)
        }
        self.window = window
        if way == "as-now-before-shown" {
            asNow(window)
        }
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) {
            self.change(window)
        }
    }

    private func asNow(_ window: NSWindow) {
        window.canHide = false
        window.collectionBehavior = everywhere
        NSApp.setActivationPolicy(.accessory)
        window.level = .floating
    }

    private func change(_ window: NSWindow) {
        switch way {
        case "as-now":
            asNow(window)
        case "as-now-high-level":
            asNow(window)
            window.level = .screenSaver
        case "as-now-then-behavior-again":
            asNow(window)
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) {
                window.collectionBehavior = []
                window.collectionBehavior = self.everywhere
            }
        case "as-now-then-shown-again":
            asNow(window)
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) {
                window.orderOut(nil)
                window.orderFrontRegardless()
            }
        case "dock-first":
            window.canHide = false
            NSApp.setActivationPolicy(.accessory)
            window.collectionBehavior = everywhere
            window.level = .floating
        case "dock-first-behavior-later":
            window.canHide = false
            NSApp.setActivationPolicy(.accessory)
            window.level = .floating
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) {
                window.collectionBehavior = self.everywhere
            }
        case "turned-into-panel", "turned-into-panel-dock-first":
            // The window library makes an ordinary window, which can only be
            // changed into a panel afterwards.
            if way == "turned-into-panel-dock-first" {
                window.canHide = false
                NSApp.setActivationPolicy(.accessory)
            }
            object_setClass(window, KeyPanel.self)
            window.styleMask.insert(.nonactivatingPanel)
            (window as? NSPanel)?.hidesOnDeactivate = false
            window.collectionBehavior = everywhere
            window.level = .floating
        case "never-in-dock", "panel":
            window.collectionBehavior = everywhere
            window.level = .floating
        default:
            break
        }
    }
}

let app = NSApplication.shared
app.setActivationPolicy(way == "never-in-dock" ? .accessory : .regular)
let delegate = Ways()
app.delegate = delegate
app.run()
