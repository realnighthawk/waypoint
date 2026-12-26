import SwiftUI

/// Waypoint on a Mac: a menu bar item that keeps Pilot running and says how it stands, and a window on what happens here.
@main
struct WaypointApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate
    @State private var device = Device()

    var body: some Scene {
        MenuBarExtra {
            Panel(device: device)
        } label: {
            MenuBarIcon(device: device)
        }
        .menuBarExtraStyle(.window)

        Window("Waypoint", id: "main") { MainWindow(device: device) }
            .defaultSize(width: 920, height: 560)
            // Opened by the person, from the menu bar or by opening the app again; not each time the Mac starts.
            .defaultLaunchBehavior(.suppressed)

        Window("Welcome to Waypoint", id: "welcome") { Welcome(device: device) }
            .windowStyle(.hiddenTitleBar)
            .windowResizability(.contentSize)
            .windowBackgroundDragBehavior(.enabled)
            .defaultPosition(.center)
            .defaultLaunchBehavior(.suppressed) // opened by MenuBarIcon, the first time
            .restorationBehavior(.disabled)

        SwiftUI.Settings { SettingsView(device: device) }
    }
}

/// Always there, so it is what opens the window when the app is opened again from the Finder, Spotlight or the Dock.
private struct MenuBarIcon: View {
    let device: Device
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Label("Waypoint", systemImage: symbol)
            .labelStyle(.iconOnly)
            .onReceive(NotificationCenter.default.publisher(for: AppDelegate.reopened)) { _ in
                open(device.welcomed || !device.needsSignIn ? "main" : "welcome")
            }
            .onChange(of: device.needsSignIn, initial: true) { _, needed in
                if needed, !device.welcomed { open("welcome") }
            }
            // A followed session shows in the menu bar while it runs, and this is what notices it begin or end.
            .task(id: device.running) {
                while !Task.isCancelled, device.running {
                    await device.refreshFollowing()
                    try? await Task.sleep(for: .seconds(2))
                }
            }
    }

    private var symbol: String {
        // An ask waits for the person, so it shows first: the eye and the bubble are for sessions already running.
        if device.asking != nil { return "hand.raised.fill" }
        if device.following != nil { return "eye.fill" }
        if device.progressing != nil { return "text.bubble.fill" }
        return device.inUse.isEmpty ? device.shown.symbol : "bolt.horizontal.circle.fill"
    }
}

private extension MenuBarIcon {
    func open(_ window: String) {
        openWindow(id: window)
        NSApplication.shared.activate()
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    static let reopened = Notification.Name("reopened")

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        NotificationCenter.default.post(name: Self.reopened, object: nil)
        return false
    }

    /// Closing the window leaves the menu bar item, and the link, running.
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
}
