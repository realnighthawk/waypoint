import Foundation
import Synchronization
import UserNotifications

/// What a notification runs: this phone links, answers what it was woken for, says so in the notification, and sleeps again.
final class NotificationService: UNNotificationServiceExtension, @unchecked Sendable { // all it keeps is behind the lock
    private let shown = Mutex<(@Sendable (Said) -> Void)?>(nil)

    override func didReceive(_ request: UNNotificationRequest, withContentHandler handler: @escaping (UNNotificationContent) -> Void) {
        nonisolated(unsafe) let content = request.content.mutableCopy() as! UNMutableNotificationContent
        nonisolated(unsafe) let handler = handler
        shown.withLock {
            $0 = { said in
                content.body = said.text
                // An ask is answered on the notification itself: Approve, or Decline.
                if said.asks {
                    content.categoryIdentifier = SessionAsk.category
                    // What it asks to follow, so Approve can begin what keeps the app running before the ask itself reaches it.
                    content.userInfo[SessionAsk.toolKey] = said.tool
                    content.userInfo[SessionAsk.idKey] = said.session
                }
                handler(content)
            }
        }
        Task { self.show(await Answer.run()) }
    }

    override func serviceExtensionTimeWillExpire() { show("An agent asked for something, and it took too long.") }

    private func show(_ said: Said) { shown.withLock { show in show?(said); show = nil } }
}

/// What the notification says, and whether it is an ask the person answers on it.
struct Said: ExpressibleByStringInterpolation, Sendable {
    let text: String
    var asks = false
    /// For an ask to follow: `<connection>__<tool>`.
    var tool: String?
    /// For an ask: which, so its answer is for it.
    var session: String?
    init(text: String, asks: Bool = false, tool: String? = nil, session: String? = nil) {
        (self.text, self.asks, self.tool, self.session) = (text, asks, tool, session)
    }
    init(stringLiteral text: String) { self.init(text: text) }
    init(stringInterpolation: DefaultStringInterpolation) { self.init(text: String(stringInterpolation: stringInterpolation)) }
}

private enum Answer {
    /// Serves what woke this phone, as Pilot does for any device that sleeps (ADR 0013), and says it in the notification.
    static func run() async -> Said {
        let pilot: Pilot
        do { pilot = try Station.start(Listener { _ in } used: { _ in }) } catch { return "Waypoint could not start: \(error.localizedDescription)" }
        switch await pilot.serveWake() {
        // Woken for a session the person must accept, not a call to answer here (ADR 0006): say so, and let the app run it.
        case .asked(let ask):
            await SessionAsk.register()
            return Said(text: "\(ask.headline).", asks: true, tool: ask.mode == .follow ? "\(ask.connection)__\(ask.tool)" : nil, session: ask.id)
        case .used(let said, let last):
            Station.lastUse = LastUse(said: last, at: .now)
            Station.redraw()
            return Said(text: said.joined(separator: "\n"))
        case .nothingUsed: return "An agent asked for something, but nothing was used."
        case .couldNotConnect(let reason): return "An agent asked for something, but this phone couldn’t connect: \(reason)"
        case .signedOut:
            Station.isSignedIn = false
            Station.redraw()
            return "You’re signed out. Open Waypoint to sign in again."
        case .off: return "Waypoint is off. Nothing was used."
        }
    }
}
