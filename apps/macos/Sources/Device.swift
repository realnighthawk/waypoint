import AppKit
import Foundation
import Network
import Observation
import SwiftUI

/// This Mac as a Waypoint device: its settings, its Pilot while running, and what it may do.
@MainActor @Observable
final class Device {
    var towerURL = UserDefaults.standard.string(forKey: "tower") ?? "" { didSet { UserDefaults.standard.set(towerURL, forKey: "tower") } }
    var name = UserDefaults.standard.string(forKey: "device") ?? "mac" { didSet { UserDefaults.standard.set(name, forKey: "device") } }
    private(set) var status = Status.off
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
    /// How this Mac stands, as the person sees it.
    var shown: Status { stopped && status == .linked ? .stopped : status }
    /// The capabilities the person has allowed, by name.
    private(set) var allowed: Set<String> = []
    let capabilities: [any OnDevice] = [CalendarCapability(), RemindersCapability(), ShortcutsCapability(), NotesCapability(), ChromeCapability(), InterfaceCapability()]
    var running: Bool { pilot != nil }
    var canStart: Bool { Self.usable(tower: towerURL, name: name) }

    @ObservationIgnored private var pilot: Pilot?
    @ObservationIgnored private let network = NWPathMonitor()

    init() {
        allowed = Set(capabilities.filter(\.allowed).map(\.name))
        if canStart { start() }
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

    func start() {
        // The old one lets go of its link first, or Tower would refuse this one as already linked.
        (pilot, status, inUse) = (nil, .connecting, [])
        do {
            let folder = URL.applicationSupportDirectory.appending(path: "Waypoint", directoryHint: .isDirectory)
            let settings = Settings(dataDir: folder.path(percentEncoded: false), secretKey: try SecretKey.load(), deviceId: name, kind: "mac", towerUrl: towerURL, stopped: stopped)
            pilot = try Pilot.start(settings: settings, offers: capabilities.map { $0.offer(on: name) }, observer: PilotObserver { [weak self] state in
                Task { @MainActor in self?.status = Status(state) }
            } used: { [weak self] calls in
                Task { @MainActor in self?.inUse = calls }
            })
        } catch {
            status = .failed(error.localizedDescription)
        }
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
        /// Not set up yet.
        case off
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
            }
        }

        var title: String {
            switch self {
            case .off: "Not set up"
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
            case .connecting, .linked: nil
            case .stopped: "Agents can’t use this Mac."
            case .down(let reason), .failed(let reason): reason
            case .notTheTower: "Another Tower answers at this address than the one this Mac knows. If you set it up anew, trust it in Settings."
            }
        }

        var symbol: String {
            switch self {
            case .off, .connecting: "point.3.connected.trianglepath.dotted"
            case .linked: "point.3.filled.connected.trianglepath.dotted"
            case .stopped: "stop.circle"
            case .down, .failed, .notTheTower: "exclamationmark.triangle"
            }
        }

        var tint: Color {
            switch self {
            case .off, .connecting: .secondary
            case .linked: .green
            case .stopped, .down, .failed, .notTheTower: .orange
            }
        }
    }

    /// Whether Pilot would take these: a web address, and a name Tower accepts.
    nonisolated static func usable(tower: String, name: String) -> Bool {
        guard let url = URL(string: tower.trimmingCharacters(in: .whitespaces)), ["http", "https"].contains(url.scheme) else { return false }
        return url.host() != nil && usable(name: name)
    }

    nonisolated static func usable(name: String) -> Bool {
        name.wholeMatch(of: /[a-z0-9]+(-[a-z0-9]+)*/) != nil
    }
}

private final class PilotObserver: Observer {
    private let changed: @Sendable (LinkState) -> Void
    private let used: @Sendable ([InUse]) -> Void
    init(_ changed: @escaping @Sendable (LinkState) -> Void, used: @escaping @Sendable ([InUse]) -> Void) { (self.changed, self.used) = (changed, used) }
    func linkChanged(state: LinkState) throws { changed(state) }
    func inUse(calls: [InUse]) throws { used(calls) }
}
