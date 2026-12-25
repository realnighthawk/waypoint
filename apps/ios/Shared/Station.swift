import Foundation
import Synchronization
import WidgetKit

/// What the app and the extension that a notification wakes both use: the person's choices, and Pilot started the same way in either.
enum Station {
    static let group = Bundle.main.object(forInfoDictionaryKey: "AppGroup") as? String ?? ""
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
    static var isSignedIn: Bool {
        get { choices.bool(forKey: "signed-in") }
        set { choices.set(newValue, forKey: "signed-in") }
    }
    /// For the Lock Screen.
    static var lastUse: LastUse? {
        get { choices.data(forKey: "last-use").flatMap { try? JSONDecoder().decode(LastUse.self, from: $0) } }
        set { choices.set(newValue.flatMap { try? JSONEncoder().encode($0) }, forKey: "last-use") }
    }
    static let control = "org.nighthawklabs.waypoint.switch"
    /// The Lock Screen and Control Center, after a change.
    static func redraw() {
        WidgetCenter.shared.reloadAllTimelines()
        ControlCenter.shared.reloadAllControls()
    }

    /// Links for a moment, so Tower hears whether this phone can be woken. False if it could not.
    static func tellTower() async -> Bool {
        let (states, heard) = AsyncStream.makeStream(of: LinkState.self)
        guard let pilot = try? start(Listener { heard.yield($0) } used: { _ in }) else { return false }
        let linked = await withTaskGroup(of: Bool.self) { group in
            group.addTask { for await state in states where state != .connecting { return state == .linked }; return false }
            group.addTask { try? await Task.sleep(for: .seconds(10)); return false }
            defer { group.cancelAll() }
            return await group.next() ?? false
        }
        if linked { try? await Task.sleep(for: .milliseconds(700)) } // what it offers follows the link
        withExtendedLifetime(pilot) {}
        return linked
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

    static var capabilities: [any OnDevice] { [ActionsCapability(), LocationCapability(), MapsCapability(), CalendarCapability(), RemindersCapability(), ContactsCapability(), HealthCapability()] }
    static let isWidget = Bundle.main.bundleIdentifier?.hasSuffix(".widget") == true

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

/// The last time an agent used this phone, in words.
struct LastUse: Codable, Equatable { let said: String; let at: Date }

/// Hears of the link and of what is in use, from Pilot's threads.
final class Listener: Observer {
    private let link: @Sendable (LinkState) -> Void
    private let used: @Sendable ([InUse]) -> Void
    init(link: @escaping @Sendable (LinkState) -> Void, used: @escaping @Sendable ([InUse]) -> Void) { (self.link, self.used) = (link, used) }
    func linkChanged(state: LinkState) throws { link(state) }
    func inUse(calls: [InUse]) throws {
        Self.now.withLock { $0 = calls }
        used(calls)
    }

    private static let now = Mutex<[InUse]>([])
    /// Who is using a capability, for it to say. Pilot tells of a call as it begins, on another thread, so it may be a moment behind.
    static func asking(_ connection: String) async -> String {
        for _ in 0..<20 {
            if let call = now.withLock({ $0.last { $0.connection == connection } }) { return call.agent.map(Agent.name(of:)) ?? "You" }
            try? await Task.sleep(for: .milliseconds(10))
        }
        return "An agent"
    }
}
