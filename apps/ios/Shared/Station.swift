import Foundation
import Security

/// What the app and the extension that a notification wakes both use: the person's choices, and Pilot started the same way in either.
enum Station {
    static let group = "group.org.nighthawklabs.waypoint"
    /// Where this build's accounts are (build.sh).
    static let hub = Bundle.main.object(forInfoDictionaryKey: "WaypointHub") as? String ?? ""
    /// The app's own, in which the browser returns the person after signing in.
    static let scheme = "org.nighthawklabs.waypoint"
    nonisolated(unsafe) static let choices = UserDefaults(suiteName: group)!

    /// The person's switch: whether agents can reach this phone at all.
    static var isOn: Bool {
        get { choices.bool(forKey: "on") }
        set { choices.set(newValue, forKey: "on") }
    }
    static var name: String {
        get { choices.string(forKey: "device") ?? "iphone" }
        set { choices.set(newValue, forKey: "device") }
    }
    /// What wakes this phone when posted to, once the hub has given it.
    static var wakeURL: String? {
        get { choices.string(forKey: "wake") }
        set { choices.set(newValue, forKey: "wake") }
    }

    /// Signed for development, so its push tokens are for Apple's other server. Only such a build carries its profile; the App Store's has none.
    static let isDevelopment: Bool = {
        guard let profile = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision"), let read = try? Data(contentsOf: profile) else { return false }
        return String(decoding: read, as: UTF8.self).contains(/<key>aps-environment<\/key>\s*<string>development/)
    }()

    static var capabilities: [any OnDevice] { [LocationCapability()] }

    /// Off, it links as a device that can't be woken and refuses every call, which is how Tower lets go of its tools.
    static func start(_ observer: any Observer) throws -> Pilot {
        let home = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group)!
        let folder = home.appending(path: "Library/Application Support/Waypoint", directoryHint: .isDirectory)
        let settings = Settings(
            dataDir: folder.path(percentEncoded: false), secretKey: try SecretKey.load(), deviceId: name, kind: "iphone", towerUrl: hub,
            signInRedirect: "\(scheme):/signed-in", wakeUrl: isOn ? wakeURL : nil, stopped: !isOn)
        return try Pilot.start(settings: settings, offers: capabilities.map { $0.offer(on: name) }, observer: observer)
    }
}

/// Hears of the link and of what is in use, from Pilot's threads.
final class Listener: Observer {
    private let link: @Sendable (LinkState) -> Void
    private let used: @Sendable ([InUse]) -> Void
    init(link: @escaping @Sendable (LinkState) -> Void, used: @escaping @Sendable ([InUse]) -> Void) { (self.link, self.used) = (link, used) }
    func linkChanged(state: LinkState) throws { link(state) }
    func inUse(calls: [InUse]) throws { used(calls) }
}
