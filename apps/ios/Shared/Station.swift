import Foundation
import Synchronization
import UIKit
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
    /// Its id at Tower, which names its tools (ADR 0008): this phone's own name, as Settings > General > About has it. iOS gives an app
    /// that name only with Apple's entitlement for it, and says "iPhone" without, so it is `iphone` until then. The app reads it each time
    /// it starts Pilot (`readName`), for the extension too, which may not.
    static var name: String { choices.string(forKey: "own-name") ?? "iphone" }

    @MainActor static func readName() {
        choices.set(DeviceName.made(from: UIDevice.current.name) ?? "iphone", forKey: "own-name")
        choices.removeObject(forKey: "device") // the name the person once typed: no more
    }
    /// The capabilities the person allows, by name, as the app last saw them.
    static var allowed: Set<String> {
        get { Set(choices.stringArray(forKey: "allowed") ?? []) }
        set { choices.set(newValue.sorted(), forKey: "allowed") }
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

    static var capabilities: [any OnDevice] { [ActionsCapability(), LocationCapability(), MapsCapability(), CalendarCapability(), RemindersCapability(), AlarmsCapability(), ContactsCapability(), HealthCapability()] }
    static let isExtension = Bundle.main.bundleURL.pathExtension == "appex"
    static let isWidget = Bundle.main.bundleIdentifier?.hasSuffix(".widget") == true

    /// Off, it links as a device that can't be woken and refuses every call, which is how Tower lets go of its tools.
    static func start(_ observer: any Observer) throws -> Pilot {
        let home = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group)!
        let folder = home.appending(path: "Library/Application Support/Waypoint", directoryHint: .isDirectory)
        let settings = Settings(
            dataDir: folder.path(percentEncoded: false), secretKey: try SecretKey.load(), deviceId: name, kind: "iphone", towerUrl: hub,
            signInRedirect: "\(scheme):/signed-in", wakeUrl: isOn ? wakeURL : nil, stopped: !isOn)
        return try Pilot.start(settings: settings, offers: capabilities.map { isWidget ? AsTheAppSaw($0).offer(on: name) : $0.offer(on: name) }, observer: observer)
    }
}

/// A capability as a widget offers it: iOS answers a widget about its own permissions, so it goes by what the app last saw.
private final class AsTheAppSaw: Capability {
    private let one: any OnDevice
    init(_ one: any OnDevice) { self.one = one }
    func tools() throws -> String {
        guard Station.allowed.contains(one.name) else { throw CapabilityError.Unavailable(reason: "\(one.title) is not allowed in the Waypoint app") }
        return type(of: one).definitions
    }
    func about(tool: String, arguments: String) throws -> String? { try one.about(tool: tool, arguments: arguments) }
    func call(tool: String, arguments: String) async throws -> String { try await one.call(tool: tool, arguments: arguments) }
    func watch(tool: String, arguments: String, changes: Changes) throws -> Bool { try one.watch(tool: tool, arguments: arguments, changes: changes) }
    func offer(on phone: String) -> Offer { Offer(name: one.name, displayName: one.title, description: one.offer(on: phone).description, capability: self) }
}

/// The last time an agent used this phone, in words.
struct LastUse: Codable, Equatable { let said: String; let at: Date }

/// Hears of the link, of what is in use and of the sessions, from Pilot's threads.
final class Listener: Observer {
    private let link: @Sendable (LinkState) -> Void
    private let used: @Sendable ([InUse]) -> Void
    private let sessions: @Sendable (SessionSigns) -> Void
    init(link: @escaping @Sendable (LinkState) -> Void, used: @escaping @Sendable ([InUse]) -> Void,
         sessions: @escaping @Sendable (SessionSigns) -> Void = { _ in }) {
        (self.link, self.used, self.sessions) = (link, used, sessions)
    }
    func linkChanged(state: LinkState) throws { link(state) }
    func sessionsChanged(now: SessionSigns) throws { sessions(now) }
    func inUse(calls: [InUse]) throws {
        Self.now.withLock { $0 = calls }
        used(calls)
    }

    private static let now = Mutex<[InUse]>([])
    /// Who is using a capability, for it to say. Pilot tells of a call as it begins, on another thread, so it may be a moment behind.
    static func asking(_ connection: String) async -> String {
        for _ in 0..<20 {
            if let call = now.withLock({ $0.last { $0.connection == connection } }) { return call.agent.map { agentName(id: $0) } ?? "You" }
            try? await Task.sleep(for: .milliseconds(10))
        }
        return "An agent"
    }
}
