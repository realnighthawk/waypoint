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
        Task {
            let said = await Answer.run()
            if said.asks { await SessionAsk.register() }
            self.show(said)
        }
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
    /// iOS gives about 30 seconds.
    static let atMost = Duration.seconds(24)
    /// How long to stay for the call this was woken for, and after the last one for another.
    static let forTheFirst = Duration.seconds(8), forAnother = Duration.seconds(3)

    struct Now { var link: LinkState?; var linkedAt: ContinuousClock.Instant?; var busy = false; var lastUse: ContinuousClock.Instant? }

    static func run() async -> Said {
        let now = Mutex(Now()), clock = ContinuousClock(), began = clock.now
        // A class, for the threads that Pilot calls from.
        final class Box: Sendable { let now: Mutex<Now>; init(_ now: consuming sending Mutex<Now>) { self.now = now } }
        let box = Box(now)
        let pilot: Pilot
        do {
            pilot = try Station.start(Listener { link in
                box.now.withLock { $0.link = link; if link == .linked, $0.linkedAt == nil { $0.linkedAt = clock.now } }
            } used: { calls in
                box.now.withLock { $0.busy = !calls.isEmpty; $0.lastUse = clock.now }
            })
        } catch { return "Waypoint could not start: \(error.localizedDescription)" }
        let before = await calls(pilot).first?.id ?? 0
        while clock.now - began < atMost {
            try? await Task.sleep(for: .milliseconds(100))
            let seen = box.now.withLock { $0 }
            let signedOut = if case .waiting = seen.link { true } else { seen.link == .signedOut }
            if signedOut { Station.isSignedIn = false; Station.redraw(); return "You’re signed out. Open Waypoint to sign in again." }
            guard let linkedAt = seen.linkedAt, !seen.busy else { continue }
            // Woken for a session the person must accept, not a call to answer here (ADR 0006): say so, and let the app run it.
            if let ask = await Self.sessionAsk(pilot) { return ask }
            if !Station.isOn, clock.now - linkedAt > .seconds(1) { return "Waypoint is off. Nothing was used." }
            if clock.now - max(linkedAt, seen.lastUse ?? linkedAt) > (seen.lastUse == nil ? forTheFirst : forAnother) { break }
        }
        let new = await calls(pilot).filter { $0.id > before }
        guard !new.isEmpty else {
            if case .down(let reason) = box.now.withLock({ $0.link }) { return "An agent asked for something, but this phone couldn’t connect: \(reason)" }
            return "An agent asked for something, but nothing was used."
        }
        var said: [String] = []
        if let last = new.first {
            Station.lastUse = LastUse(said: last.sentence, at: last.at)
            Station.redraw()
        }
        for call in new.reversed() where !said.contains(call.sentence) { said.append(call.sentence) }
        return Said(text: said.joined(separator: "\n"))
    }

    private struct Listed: Decodable { let items: [Call] }
    private static func calls(_ pilot: Pilot) async -> [Call] {
        guard let answer = try? await pilot.request(method: "GET", path: "/api/calls?limit=20", body: nil) else { return [] }
        return (try? Wire.decoder.decode(Listed.self, from: Data(answer.utf8)))?.items ?? []
    }

    /// The ask waiting for the person, if this phone was woken for a session (ADR 0006) rather than a call: the latest, which it was woken
    /// for. The phone writes who asks, as ADR 0005 means: the notification Apple and the router sent named nothing.
    private struct Asked: Decodable {
        struct Signs: Decodable { let asks: [Ask] }
        struct Ask: Decodable { let id, mode, connection, tool, headline: String }
        let signs: Signs
    }
    private static func sessionAsk(_ pilot: Pilot) async -> Said? {
        guard let said = try? await pilot.request(method: "GET", path: "/api/sessions", body: nil),
            let ask = (try? Wire.decoder.decode(Asked.self, from: Data(said.utf8)))?.signs.asks.last
        else { return nil }
        let follows = ask.mode == "follow"
        return Said(text: "\(ask.headline).", asks: true, tool: follows ? "\(ask.connection)__\(ask.tool)" : nil, session: ask.id)
    }
}
