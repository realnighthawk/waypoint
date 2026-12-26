import CoreLocation
import Foundation
import MapKit

/// Where this phone is, asked once at a time.
final class LocationCapability: OnDevice {
    let name = "location"
    let title = "Location"
    let symbol = "location"
    let summary = "Where this phone is."
    let privacyPane: String? = nil

    static let definitions = """
    [{"name":"current_location","title":"Current location",
      "description":"Where this phone is now: coordinates, how accurate they are in metres, when they were measured, and the nearest address if there is one. Takes a few seconds.",
      "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
      "annotations":{"readOnlyHint":true,"openWorldHint":false}}]
    """

    struct Place: Encodable {
        let latitude, longitude, accuracyMeters: Double
        let measuredAt: Date
        let address: String?
    }

    /// Only “Always” counts: agents mostly ask while the phone is locked.
    var allowed: Bool { CLLocationManager().authorizationStatus == .authorizedAlways }

    func ask() async -> Bool { await LocationPermission.ask() == .authorizedAlways }

    func about(tool: String, arguments: String) throws -> String? { "where this phone is" }

    func run(_ tool: String, _ input: Data) async throws -> any Encodable {
        guard tool == "current_location" else { throw failed("no tool named \(tool)") }
        // While a session is following location, the tracker has the latest fix, so this is answered at once. On its own, a call asks once.
        let found: CLLocation
        if let latest = await LocationTracking.shared.latest { found = latest } else { found = try await Fix.now() }
        return await Self.place(of: found)
    }

    /// Followed, it says where the phone is each time it moves, as iOS tells the app: nothing is asked again while it lies still.
    func watch(tool: String, arguments: String, changes: Changes) throws -> Bool {
        guard tool == "current_location", allowed else { return false }
        Task { @MainActor in LocationTracking.shared.watch(changes) }
        return true
    }

    /// A fix as agents read it, with its address looked up once.
    static func place(of found: CLLocation) async -> Place {
        Place(
            latitude: found.coordinate.latitude, longitude: found.coordinate.longitude, accuracyMeters: found.horizontalAccuracy.rounded(),
            measuredAt: found.timestamp, address: await address(of: found))
    }

    /// Nice to have, so it is not waited for long.
    private static func address(of found: CLLocation) async -> String? {
        await withTaskGroup(of: String?.self) { group in
            group.addTask { try? await MKReverseGeocodingRequest(location: found)?.mapItems.first?.address?.fullAddress }
            group.addTask { try? await Task.sleep(for: .seconds(3)); return nil }
            defer { group.cancelAll() }
            return await group.next() ?? nil
        }
    }
}

/// Keeps location flowing for a session the person accepted (ADR 0006). With the location background mode, iOS keeps this app alive
/// while it is locked to deliver these, so a following session can keep saying where the phone is. It runs only while such a
/// session runs, and iOS shows its own indicator the whole time, so "location is flowing" is never silent.
@MainActor
final class LocationTracking: NSObject, @preconcurrency CLLocationManagerDelegate {
    static let shared = LocationTracking()

    private let manager = CLLocationManager()
    private(set) var latest: CLLocation?
    private(set) var running = false
    /// Where a follow hears each move, while one watches.
    private var changes: Changes?
    /// The last move being said, so each is said after the one before it, however long its address takes.
    private var saying: Task<Void, Never>?

    private override init() {
        super.init()
        manager.delegate = self
        manager.desiredAccuracy = kCLLocationAccuracyHundredMeters
        // A new place only once the phone has moved as far as these readings can tell apart. Without it, a phone that lies still
        // gives a new reading every few seconds, each with its own time, and the session says each one to the agent as a change.
        manager.distanceFilter = 100
    }

    /// Starts keeping location flowing, for a session the person accepted. Flowing in the background needs Always, which the
    /// location capability is only offered with; without it, this still flows while the app is open.
    func begin() {
        guard !running else { return }
        manager.allowsBackgroundLocationUpdates = manager.authorizationStatus == .authorizedAlways
        manager.showsBackgroundLocationIndicator = true
        manager.startUpdatingLocation()
        running = true
    }

    /// Stops: the session ended, or the person stopped it. The cached fix goes too, so a call asked after this asks fresh.
    func end() {
        changes = nil
        guard running else { return }
        manager.stopUpdatingLocation()
        running = false
        latest = nil
    }

    /// A follow hears each move from now on, starting with where the phone is, if that is known yet.
    func watch(_ changes: Changes) {
        self.changes = changes
        begin()
        if let latest { say(latest) }
    }

    func locationManager(_: CLLocationManager, didUpdateLocations found: [CLLocation]) {
        guard let last = found.last else { return }
        latest = last
        say(last)
    }

    /// Tells the follow of one move, after the one before it. Once nobody follows, it stops telling.
    private func say(_ fix: CLLocation) {
        guard let changes else { return }
        let before = saying
        saying = Task {
            await before?.value
            let place = await LocationCapability.place(of: fix)
            guard let answer = try? Wire.encoder.encode(place) else { return }
            if !changes.said(answer: String(decoding: answer, as: UTF8.self)), self.changes === changes { self.changes = nil }
        }
    }
}

/// One reading.
@MainActor
final class Fix: NSObject, @preconcurrency CLLocationManagerDelegate {
    private let manager = CLLocationManager()
    private var waiting: CheckedContinuation<CLLocation, any Error>?

    static func now() async throws -> CLLocation {
        let fix = Fix()
        return try await withCheckedThrowingContinuation { waiting in
            fix.waiting = waiting
            fix.manager.delegate = fix
            fix.manager.desiredAccuracy = kCLLocationAccuracyHundredMeters
            fix.manager.requestLocation()
            Task {
                try? await Task.sleep(for: .seconds(12))
                fix.end(.failure(failed("this phone could not tell where it is")))
            }
        }
    }

    private func end(_ result: Result<CLLocation, any Error>) {
        waiting?.resume(with: result)
        waiting = nil
    }

    func locationManager(_: CLLocationManager, didUpdateLocations found: [CLLocation]) {
        if let last = found.last { end(.success(last)) }
    }
    func locationManager(_: CLLocationManager, didFailWithError _: any Error) { end(.failure(failed("this phone could not tell where it is"))) }
}

/// iOS asks in two steps: while the app is used, then always.
@MainActor
private final class LocationPermission: NSObject, @preconcurrency CLLocationManagerDelegate {
    private let manager = CLLocationManager()
    private var waiting: CheckedContinuation<Void, Never>?

    static func ask() async -> CLAuthorizationStatus {
        let asking = LocationPermission()
        asking.manager.delegate = asking
        if asking.manager.authorizationStatus == .notDetermined {
            await withCheckedContinuation { asking.waiting = $0; asking.manager.requestWhenInUseAuthorization() }
        }
        if asking.manager.authorizationStatus == .authorizedWhenInUse {
            // iOS asks for this once, and answers nothing if it doesn't ask.
            await withCheckedContinuation { waiting in
                asking.waiting = waiting
                asking.manager.requestAlwaysAuthorization()
                Task { try? await Task.sleep(for: .seconds(1)); if !asking.covered { asking.end() } }
            }
        }
        return asking.manager.authorizationStatus
    }

    /// iOS's own question is on the screen.
    private var covered: Bool { AppState.isCovered() }
    private func end() { waiting?.resume(); waiting = nil }
    func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) { if manager.authorizationStatus != .notDetermined { end() } }
}

/// Set by the app: an extension has no screen to be covered.
@MainActor enum AppState { static var isCovered: () -> Bool = { false } }
