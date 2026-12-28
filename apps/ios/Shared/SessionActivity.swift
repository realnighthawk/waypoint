import ActivityKit
import AppIntents
import CryptoKit
import Foundation
import UserNotifications

/// The notification that tells of an agent's ask to follow or report here, with its answers on it (ADR 0006 decision 2). Approve
/// asks for the person's face or code and opens Waypoint, which accepts, so the session starts as it does from the app; Decline
/// needs neither.
enum SessionAsk {
    static let category = "org.nighthawklabs.waypoint.session-ask"
    static let approve = "approve", decline = "decline"
    /// Where the notification says what an ask to follow is for, and which ask it is.
    static let toolKey = "session-tool", idKey = "session-id"

    static var notificationCategory: UNNotificationCategory {
        UNNotificationCategory(identifier: category, actions: [
            UNNotificationAction(identifier: approve, title: "Approve", options: [.authenticationRequired, .foreground]),
            UNNotificationAction(identifier: decline, title: "Decline", options: [.destructive]),
        ], intentIdentifiers: [])
    }

    /// Adds this one to the categories already registered, from the extension too: its answers must be there even if the app has
    /// not run since the phone started.
    static func register() async {
        let center = UNUserNotificationCenter.current()
        var all = await center.notificationCategories().filter { $0.identifier != category }
        all.insert(notificationCategory)
        center.setNotificationCategories(all)
    }
}

/// The sign that a session runs on this phone, on the Lock Screen and in the Dynamic Island (ADR 0006 decision 2): who asks and
/// what for, the time left, and for an agent's progress its latest step. A sign, not a connection.
struct SessionActivity: ActivityAttributes {
    /// Which session it is, so its Stop ends that one, whatever the app was doing meanwhile.
    let session: String
    /// The key Tower seals this session's steps with, made here for it (ADR 0007 decision 5), 32 bytes, base64. Kept with the sign on this
    /// phone alone: a push carries only the content state, and the sign and its key go together.
    let key: String?
    /// Who asks and what for, in words: "Claude is following location".
    let headline: String
    /// When it ends by itself.
    let endsAt: Date
    /// What it is, as a symbol.
    let symbol: String

    /// What changes while it shows: the agent's latest step, for progress. The time left is drawn from `endsAt`. The app sets `step`
    /// itself while it runs; while the phone sleeps a push sets `sealed`, the step as Tower sealed it, or `unshown` for one too long to
    /// come in a push, which the app shows in full.
    struct ContentState: Codable, Hashable {
        var step: String?
        var sealed: String?
        var unshown: Bool?
    }

    static func newKey() -> String {
        SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }.base64EncodedString()
    }

    /// The step to show: the sealed one opened with this sign's key, as this session's, else the one the app set.
    func step(in state: ContentState) -> String? {
        if let sealed = state.sealed, let key, let key = Data(base64Encoded: key), let sealed = Data(base64Encoded: sealed),
           let box = try? AES.GCM.SealedBox(combined: sealed),
           let plain = try? AES.GCM.open(box, using: SymmetricKey(data: key), authenticating: Data(session.utf8)) {
            return String(decoding: plain, as: UTF8.self)
        }
        if state.unshown == true { return "A new step. Open Waypoint to read it." }
        return state.step
    }
}

/// The Stop on the sign. iOS runs it in the app, which ends the session as its own Stop does.
struct StopSession: LiveActivityIntent {
    static let title: LocalizedStringResource = "Stop"
    static let description = IntentDescription("Stop what an agent is following or reporting on this phone.")

    /// Which session, by its id: iOS may have stopped the app and started it again just for this, so it may not know the session itself.
    @Parameter(title: "Session") var session: String

    init() { session = "" }
    init(session: String) { self.session = session }

    /// Set by the app. A widget never runs this: iOS gives a Live Activity's intent to the app.
    @MainActor static var stop: @MainActor @Sendable (String) async -> Void = { _ in }

    @MainActor
    func perform() async throws -> some IntentResult {
        await Self.stop(session)
        return .result()
    }
}
