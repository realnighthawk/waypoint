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
    /// Agents' asks waiting for the person, and the sessions running, as Pilot tells them (ADR 0011, 0013).
    private(set) var sessions = SessionSigns(seq: 0, asks: [], running: [])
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

    /// The person ends one session, or declines one ask, by its id; the others go on.
    func stop(session id: String) async { await pilot?.stop(id: id) }

    /// The person accepts one ask by its id, so its session runs.
    func accept(session id: String) async { await pilot?.accept(id: id) }

    /// Told by Pilot; one told before another may arrive after it, so the latest is kept.
    private func told(_ now: SessionSigns) {
        if now.seq > sessions.seq { sessions = now }
    }

    func start() {
        // The old one lets go of its link first, or Tower would refuse this one as already linked.
        (pilot, status, inUse, account, sessions) = (nil, .connecting, [], nil, SessionSigns(seq: 0, asks: [], running: []))
        name = Self.ownName
        do {
            let folder = URL.applicationSupportDirectory.appending(path: "Waypoint", directoryHint: .isDirectory)
            let settings = Settings(dataDir: folder.path(percentEncoded: false), secretKey: try SecretKey.load(), deviceId: name, kind: "mac", towerUrl: tower, signInRedirect: "\(Self.scheme):/signed-in", wakeUrl: nil, stopped: stopped)
            pilot = try Pilot.start(settings: settings, offers: capabilities.map { $0.offer(on: name) }, observer: PilotObserver { [weak self] state in
                Task { @MainActor in await self?.linkChanged(to: state) }
            } used: { [weak self] calls in
                Task { @MainActor in self?.inUse = calls }
            } sessions: { [weak self] now in
                Task { @MainActor in self?.told(now) }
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
    private let sessions: @Sendable (SessionSigns) -> Void
    init(_ changed: @escaping @Sendable (LinkState) -> Void, used: @escaping @Sendable ([InUse]) -> Void, sessions: @escaping @Sendable (SessionSigns) -> Void) {
        (self.changed, self.used, self.sessions) = (changed, used, sessions)
    }
    func linkChanged(state: LinkState) throws { changed(state) }
    func inUse(calls: [InUse]) throws { used(calls) }
    func sessionsChanged(now: SessionSigns) throws { sessions(now) }
}
