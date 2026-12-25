import Foundation
import Synchronization
import UserNotifications

/// What a notification runs: this phone links, answers what it was woken for, says so in the notification, and sleeps again.
final class NotificationService: UNNotificationServiceExtension, @unchecked Sendable { // all it keeps is behind the lock
    private let shown = Mutex<(@Sendable (String) -> Void)?>(nil)

    override func didReceive(_ request: UNNotificationRequest, withContentHandler handler: @escaping (UNNotificationContent) -> Void) {
        nonisolated(unsafe) let content = request.content.mutableCopy() as! UNMutableNotificationContent
        nonisolated(unsafe) let handler = handler
        shown.withLock { $0 = { said in content.body = said; handler(content) } }
        Task { self.show(await Answer.run()) }
    }

    override func serviceExtensionTimeWillExpire() { show("An agent asked for something, and it took too long.") }

    private func show(_ said: String) { shown.withLock { show in show?(said); show = nil } }
}

private enum Answer {
    /// iOS gives about 30 seconds.
    static let atMost = Duration.seconds(24)
    /// How long to stay for the call this was woken for, and after the last one for another.
    static let forTheFirst = Duration.seconds(8), forAnother = Duration.seconds(3)

    struct Now { var link: LinkState?; var linkedAt: ContinuousClock.Instant?; var busy = false; var lastUse: ContinuousClock.Instant? }

    static func run() async -> String {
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
            if seen.link == .signedOut { Station.isSignedIn = false; Station.redraw(); return "You’re signed out. Open Waypoint to sign in again." }
            guard let linkedAt = seen.linkedAt, !seen.busy else { continue }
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
        return said.joined(separator: "\n")
    }

    private struct Listed: Decodable { let items: [Call] }
    private static func calls(_ pilot: Pilot) async -> [Call] {
        guard let answer = try? await pilot.request(method: "GET", path: "/api/calls?limit=20", body: nil) else { return [] }
        return (try? Wire.decoder.decode(Listed.self, from: Data(answer.utf8)))?.items ?? []
    }
}
