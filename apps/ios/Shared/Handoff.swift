import Foundation
import UserNotifications

/// Something an agent prepared that only the person can start, since iOS opens an app for a tap and nothing else. It is kept as what to do, apart
/// from where it is shown: a notification, the app, and a car's screen, which opens it through its own scene.
struct Handoff: Codable, Identifiable, Equatable {
    enum Action: Codable, Equatable {
        case open(URL)
        /// Shown written, for the person to send.
        case message(to: [String], text: String)
        /// Songs by their numbers in Apple Music, and their page there for a phone that can't play them.
        case play(songs: [String], page: URL?)
        case playlist(String)
    }
    let id: UUID
    /// What starting it does, in words of this app's and never of an agent's: “Start directions to SFO?”
    let title: String
    let detail: String
    let by: String
    let at: Date
    let action: Action
    var symbol = "arrow.up.forward.app"
}

extension Handoff {
    static let category = "handoff"
    /// Shown on a car's screen as well.
    static let drivingCategory = "handoff-driving"
    /// Told to the app when the extension prepares one.
    static let changed = "org.nighthawklabs.waypoint.handoffs"

    /// Directions and phone calls: the rest is not for a driver.
    var isForDriving: Bool {
        guard case .open(let url) = action else { return false }
        return url.scheme == "tel" || url.host() == "maps.apple.com" || url.absoluteString.hasPrefix("https://www.google.com/maps/dir/")
    }

    private static let kept = "handoffs"
    /// Directions from this morning are no use by noon.
    private static let good: TimeInterval = 60 * 60

    /// Newest first.
    static var waiting: [Handoff] {
        let all = Station.choices.data(forKey: kept).flatMap { try? JSONDecoder().decode([Handoff].self, from: $0) } ?? []
        return all.filter { $0.at.timeIntervalSinceNow > -good }
    }

    private static func keep(_ handoffs: [Handoff]) { Station.choices.set(try? JSONEncoder().encode(Array(handoffs.prefix(10))), forKey: kept) }

    /// Keeps it, and shows it over whatever the person is doing.
    func show() async throws {
        let center = UNUserNotificationCenter.current()
        guard await center.notificationSettings().authorizationStatus == .authorized else {
            throw failed("this phone does not allow Waypoint to show notifications, so the person could not be asked")
        }
        Self.keep([self] + Self.waiting)
        let content = UNMutableNotificationContent()
        (content.title, content.body, content.sound) = (title, "\(detail)\n\(by) prepared this. Tap to continue.", .default)
        (content.categoryIdentifier, content.userInfo) = (isForDriving ? Self.drivingCategory : Self.category, ["handoff": id.uuidString])
        try await center.add(UNNotificationRequest(identifier: id.uuidString, content: content, trigger: nil))
        CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(), CFNotificationName(Self.changed as CFString), nil, nil, true)
    }

    /// Started, or dismissed.
    static func done(_ id: UUID) {
        keep(waiting.filter { $0.id != id })
        UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [id.uuidString])
    }
}
