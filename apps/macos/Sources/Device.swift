import AppKit
import AuthenticationServices
import Foundation
import Network
import Observation
import SwiftUI

/// This Mac as a Waypoint device: its settings, its Pilot while running, and what it may do.
@MainActor @Observable
final class Device {
    /// The address of the person's own Tower, if they run one; without it, this Mac goes by their account, at `hub`.
    var ownTower = UserDefaults.standard.string(forKey: "tower") ?? "" { didSet { UserDefaults.standard.set(ownTower, forKey: "tower") } }
    /// Its id at Tower, which names its tools (ADR 0008): this Mac's own name, as System Settings > General > Sharing has it, read each
    /// time Pilot starts. Renaming the Mac renames the device; Tower keeps it the same device.
    private(set) var name = Device.ownName
    private(set) var status = Status.off
    /// Signed out, and waiting to be added in the Hub with this code (ADR 0009); the Mac may still be signed in here.
    private(set) var waitingCode: String?
    /// Who is signed in, if Tower asks for that.
    private(set) var account: String?
    /// The person has been through the first window.
    var welcomed = UserDefaults.standard.bool(forKey: "welcomed") { didSet { UserDefaults.standard.set(welcomed, forKey: "welcomed") } }
    /// Nothing can work before the person signs in, or names a Tower of their own.
    var needsSignIn: Bool { status == .signedOut || status == .off }
    /// The person's stop: nothing runs here until they resume, also after the app is opened again.
    var stopped = UserDefaults.standard.bool(forKey: "stopped") {
        didSet {
            UserDefaults.standard.set(stopped, forKey: "stopped")
            pilot?.setStopped(stopped: stopped)
        }
    }
    /// The apps Interface may use, by bundle id.
    var interfaceApps = InterfaceCapability.apps { didSet { InterfaceCapability.apps = interfaceApps } }
    /// The calls running now.
    private(set) var inUse: [InUse] = []
    /// What this Mac is following for an agent, if anything (ADR 0006).
    private(set) var following: Following?
    /// An agent's ask to do something here, waiting for the person's answer, if any (ADR 0006).
    private(set) var asking: Asking?
    /// An agent's progress showing on this Mac now, if any (ADR 0006).
    private(set) var progressing: Progress?
    /// How this Mac stands, as the person sees it.
    var shown: Status { stopped && status == .linked ? .stopped : status }
    /// The capabilities the person has allowed, by name.
    private(set) var allowed: Set<String> = []
    let capabilities: [any OnDevice] = [CalendarCapability(), RemindersCapability(), ShortcutsCapability(), NotesCapability(), ChromeCapability(), InterfaceCapability()]
    var running: Bool { pilot != nil }
    private var tower: String { ownTower.isEmpty ? Self.hub ?? "" : ownTower }

    @ObservationIgnored private var pilot: Pilot?
    @ObservationIgnored private let network = NWPathMonitor()

    init() {
        allowed = Set(capabilities.filter(\.allowed).map(\.name))
        UserDefaults.standard.removeObject(forKey: "device") // the name the person once typed: no more
        if Self.usable(tower: tower) { start() }
        // Back on a network, or awake: Tower may be reachable now, and the next retry could be a minute away.
        network.pathUpdateHandler = { [weak self] path in
            guard path.status == .satisfied else { return }
            Task { @MainActor in self?.dial() }
        }
        network.start(queue: .global())
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor in self?.dial() }
        }
    }

    /// Asks this Mac's own Pilot, for the window.
    func ask(_ method: String, _ path: String, _ body: String? = nil) async throws -> String {
        guard let pilot else { throw failed("Waypoint is not running") }
        return try await pilot.request(method: method, path: path, body: body)
    }

    /// Takes the next Tower that answers as this Mac's own.
    func trustTower() async throws { _ = try await ask("DELETE", "/api/tower") }

    /// Tries Tower now, if it is not linked.
    func dial() { pilot?.dial() }

    /// What this Mac is following or showing for an agent, and any ask waiting for the person, read again while the panel is open.
    func refreshFollowing() async {
        struct Answer: Decodable { let session: Following?; let ask: Asking?; let progress: Progress? }
        let answer = try? Wire.decoder.decode(Answer.self, from: Data(try await ask("GET", "/api/sessions").utf8))
        (following, asking, progressing) = (answer?.session, answer?.ask, answer?.progress)
    }

    /// The person ends what is being followed, or declines the ask waiting for them.
    func stopFollowing() async {
        _ = try? await ask("POST", "/api/sessions/stop")
        await refreshFollowing()
    }

    /// The person accepts the ask waiting for them, so its session runs.
    func acceptFollowing() async {
        _ = try? await ask("POST", "/api/sessions/accept")
        await refreshFollowing()
    }

    func start() {
        // The old one lets go of its link first, or Tower would refuse this one as already linked.
        (pilot, status, inUse, account) = (nil, .connecting, [], nil)
        name = Self.ownName
        do {
            let folder = URL.applicationSupportDirectory.appending(path: "Waypoint", directoryHint: .isDirectory)
            let settings = Settings(dataDir: folder.path(percentEncoded: false), secretKey: try SecretKey.load(), deviceId: name, kind: "mac", towerUrl: tower, signInRedirect: "\(Self.scheme):/signed-in", wakeUrl: nil, stopped: stopped)
            pilot = try Pilot.start(settings: settings, offers: capabilities.map { $0.offer(on: name) }, observer: PilotObserver { [weak self] state in
                Task { @MainActor in await self?.linkChanged(to: state) }
            } used: { [weak self] calls in
                Task { @MainActor in self?.inUse = calls }
            })
        } catch {
            status = .failed(error.localizedDescription)
        }
    }

    private func linkChanged(to state: LinkState) async {
        status = Status(state)
        if case .waiting(let code) = state { waitingCode = code } else if state != .connecting { waitingCode = nil }
        account = try? await pilot?.account()
    }

    /// Signs in through the person's browser. Closing it is an answer, not a problem.
    func signIn(in browser: WebAuthenticationSession) async throws {
        guard let pilot, let url = URL(string: try await pilot.signIn()) else { throw failed("Waypoint is not running") }
        do {
            let returned = try await browser.authenticate(using: url, callback: .customScheme(Self.scheme), additionalHeaderFields: [:])
            try await pilot.finishSignIn(returned: returned.absoluteString)
            status = .connecting
        } catch ASWebAuthenticationSessionError.canceledLogin {} catch is CancellationError {}
    }

    func signOut() async throws {
        try await pilot?.signOut()
        start() // the open link goes with the old one
    }

    func allow(_ capability: any OnDevice) async {
        if !(await capability.ask()), let pane = capability.privacyPane,
           let settings = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)") {
            NSWorkspace.shared.open(settings) // refused, now or before: only there can it be changed
        }
        refreshPermissions()
    }

    func forbid(_ capability: any Forbiddable) {
        capability.forbid()
        refreshPermissions()
    }

    /// The person may change a permission in System Settings at any time.
    func refreshPermissions() {
        let now = Set(capabilities.filter(\.allowed).map(\.name))
        for changed in now.symmetricDifference(allowed) { pilot?.reopen(name: changed) }
        allowed = now
    }
}

extension Device {
    enum Status: Equatable {
        /// Not set up yet: no Tower is named.
        case off
        /// Tower asks who this is.
        case signedOut
        case connecting, linked
        /// Linked, and the person has stopped agents from using it.
        case stopped
        /// Tried again by itself.
        case down(String)
        /// Another Tower answered than the one this Mac knows.
        case notTheTower
        /// Pilot itself did not start.
        case failed(String)

        init(_ link: LinkState) {
            switch link {
            case .connecting: self = .connecting
            case .linked: self = .linked
            case .down(let reason): self = .down(reason)
            case .notTheTower: self = .notTheTower
            // Waiting to be added in the Hub is being signed out, with a code (`waitingCode`).
            case .signedOut, .waiting: self = .signedOut
            }
        }

        var title: String {
            switch self {
            case .off: "Not set up"
            case .signedOut: "Signed out"
            case .connecting: "Connecting"
            case .linked: "Connected"
            case .stopped: "Stopped"
            case .down: "Can’t reach Tower"
            case .notTheTower: "This isn’t your Tower"
            case .failed: "Waypoint couldn’t start"
            }
        }

        var detail: String? {
            switch self {
            case .off: "Add your Tower’s address in Settings."
            case .signedOut: "Sign in, and your agents can use this Mac."
            case .connecting, .linked: nil
            case .stopped: "Agents can’t use this Mac."
            case .down(let reason), .failed(let reason): reason
            case .notTheTower: "Another Tower answers at this address than the one this Mac knows. If you set it up anew, trust it in Settings."
            }
        }

        var symbol: String {
            switch self {
            case .off, .connecting: "point.3.connected.trianglepath.dotted"
            case .signedOut: "person.crop.circle.badge.exclamationmark"
            case .linked: "point.3.filled.connected.trianglepath.dotted"
            case .stopped: "stop.circle"
            case .down, .failed, .notTheTower: "exclamationmark.triangle"
            }
        }

        var tint: Color {
            switch self {
            case .off, .connecting: .secondary
            case .linked: .green
            case .signedOut, .stopped, .down, .failed, .notTheTower: .orange
            }
        }
    }

    /// Where this build's accounts are (build.sh). None: everyone who uses it names a Tower of their own.
    nonisolated static let hub = (Bundle.main.object(forInfoDictionaryKey: "WaypointHub") as? String).flatMap { usable(tower: $0) ? $0 : nil }
    /// The app's own, in which the browser returns the person after signing in.
    nonisolated static let scheme = "org.nighthawklabs.waypoint"

    /// Whether Pilot would dial it.
    nonisolated static func usable(tower: String) -> Bool {
        guard let url = URL(string: tower.trimmingCharacters(in: .whitespaces)), ["http", "https"].contains(url.scheme) else { return false }
        return url.host() != nil
    }

    /// This Mac's own name, as Tower takes one.
    nonisolated static var ownName: String { DeviceName.made(from: Host.current().localizedName ?? "") ?? "mac" }
}

private final class PilotObserver: Observer {
    private let changed: @Sendable (LinkState) -> Void
    private let used: @Sendable ([InUse]) -> Void
    init(_ changed: @escaping @Sendable (LinkState) -> Void, used: @escaping @Sendable ([InUse]) -> Void) { (self.changed, self.used) = (changed, used) }
    func linkChanged(state: LinkState) throws { changed(state) }
    func inUse(calls: [InUse]) throws { used(calls) }
}
