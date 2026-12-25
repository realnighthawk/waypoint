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
    var allowed: Bool {
        // iOS answers a widget about widgets, so it goes by what the app last saw.
        if Station.isWidget { return Station.choices.bool(forKey: "location-allowed") }
        let allowed = CLLocationManager().authorizationStatus == .authorizedAlways
        Station.choices.set(allowed, forKey: "location-allowed")
        return allowed
    }

    func ask() async -> Bool { await LocationPermission.ask() == .authorizedAlways }

    func about(tool: String, arguments: String) throws -> String? { "where this phone is" }

    func run(_ tool: String, _ input: Data) async throws -> any Encodable {
        guard tool == "current_location" else { throw failed("no tool named \(tool)") }
        let found = try await Fix.now()
        return Place(
            latitude: found.coordinate.latitude, longitude: found.coordinate.longitude, accuracyMeters: found.horizontalAccuracy.rounded(),
            measuredAt: found.timestamp, address: await address(of: found))
    }

    /// Nice to have, so it is not waited for long.
    private func address(of found: CLLocation) async -> String? {
        await withTaskGroup(of: String?.self) { group in
            group.addTask { try? await MKReverseGeocodingRequest(location: found)?.mapItems.first?.address?.fullAddress }
            group.addTask { try? await Task.sleep(for: .seconds(3)); return nil }
            defer { group.cancelAll() }
            return await group.next() ?? nil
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
