import CoreLocation
import Foundation
import MapKit

/// Apple Maps, from where this phone is. macOS and iOS ask nothing for it, so the app keeps the person's own answer.
final class MapsCapability: OnDevice {
    let name = "apple-maps"
    let title = "Maps"
    let symbol = "map"
    let summary = "Places, and how long it takes to get there."
    let privacyPane: String? = nil

    static let definitions = """
    [{"name":"find_places","title":"Find places",
      "description":"Places by name or kind (coffee, a pharmacy, an address) in Apple Maps, nearest first, with their address, phone number and distance. Looks around this phone unless near says where.",
      "inputSchema":{"type":"object","properties":{
        "query":{"type":"string","description":"What to look for: coffee, Blue Bottle, 1 Infinite Loop Cupertino"},
        "near":{"type":"string","description":"An address or place to look around instead of this phone"}},"required":["query"],"additionalProperties":false},
      "annotations":{"readOnlyHint":true,"openWorldHint":true}},
     {"name":"travel_time","title":"Travel time",
      "description":"How long it takes to get somewhere now, or leaving at a time, by Apple Maps: minutes, distance and when one would arrive. Check in the answer that `to` is the place you meant. From this phone unless from says where.",
      "inputSchema":{"type":"object","properties":{
        "to":{"type":"string","description":"An address or a place"},
        "from":{"type":"string","description":"An address or a place to start from instead of this phone"},
        "by":{"type":"string","enum":["car","walking","transit"],"description":"car unless said"},
        "leave_at":{"type":"string","description":"When to leave, like 2026-01-31T09:00:00-08:00. Now unless said"}},"required":["to"],"additionalProperties":false},
      "annotations":{"readOnlyHint":true,"openWorldHint":true}}]
    """

    private struct Search: Decodable { let query: String; let near: String? }
    private struct Trip: Decodable {
        enum Way: String, Decodable { case car, walking, transit }
        let to: String
        let from: String?
        let by: Way?
        let leaveAt: Date?
    }
    struct Place: Encodable { let name: String?; let address, phone: String?; let latitude, longitude: Double; let distanceMeters: Double? }
    struct Time: Encodable { let to: Place; let minutes, distanceMeters: Double; let leave, arrive: Date }

    var allowed: Bool { Station.choices.bool(forKey: "maps-allowed") }
    func ask() async -> Bool { Station.choices.set(true, forKey: "maps-allowed"); return true }

    func about(tool: String, arguments: String) throws -> String? {
        let input = Data(arguments.utf8)
        if tool == "find_places" { return (try? Wire.decoder.decode(Search.self, from: input)).map { "places for “\($0.query)”" } }
        return (try? Wire.decoder.decode(Trip.self, from: input)).map { "how long it takes to get to \($0.to)" }
    }

    func run(_ tool: String, _ input: Data) async throws -> any Encodable {
        switch tool {
        case "find_places":
            let asked = try Wire.decoder.decode(Search.self, from: input)
            let around = try await start(asked.near).location
            let found = try await near(asked.query, around)
            return found.map { place($0, from: around) }.sorted { ($0.distanceMeters ?? .infinity) < ($1.distanceMeters ?? .infinity) }.prefix(10).map(\.self)
        case "travel_time":
            let asked = try Wire.decoder.decode(Trip.self, from: input)
            let from = try await start(asked.from)
            guard let to = try await search(asked.to, around: from.location).first else { throw failed("Apple Maps knows no place called \(asked.to)") }
            let request = MKDirections.Request()
            (request.source, request.destination) = (from, to)
            request.transportType = switch asked.by ?? .car { case .car: .automobile; case .walking: .walking; case .transit: .transit }
            request.departureDate = asked.leaveAt
            do {
                let eta = try await MKDirections(request: request).calculateETA()
                return Time(to: place(to, from: from.location), minutes: (eta.expectedTravelTime / 60).rounded(), distanceMeters: eta.distance.rounded(), leave: eta.expectedDepartureDate, arrive: eta.expectedArrivalDate)
            } catch { throw failed("Apple Maps found no way there by \((asked.by ?? .car).rawValue)") }
        default: throw failed("no tool named \(tool)")
        }
    }

    /// The nearest place that fits, and how many minutes away it is, if Apple Maps can tell.
    func reach(_ named: String, by way: String) async throws -> (Place, minutes: Double?) {
        let here = LocationCapability().allowed ? try? await Fix.now() : nil
        guard let to = try await search(named, around: here).first else { throw failed("Apple Maps knows no place called \(named)") }
        let request = MKDirections.Request()
        (request.source, request.destination) = (.forCurrentLocation(), to)
        if let here { request.source = MKMapItem(location: here, address: nil) }
        request.transportType = switch way { case "walking": .walking; case "transit": .transit; case "cycling": .cycling; default: .automobile }
        let eta = here == nil ? nil : try? await MKDirections(request: request).calculateETA()
        return (place(to, from: here ?? to.location), eta.map { ($0.expectedTravelTime / 60).rounded() })
    }

    private func start(_ named: String?) async throws -> MKMapItem {
        guard let named else {
            guard LocationCapability().allowed else { throw failed("this phone's location is not allowed; say where from") }
            return MKMapItem(location: try await Fix.now(), address: nil)
        }
        guard let found = try await search(named, around: nil).first else { throw failed("Apple Maps knows no place called \(named)") }
        return found
    }

    /// Apple Maps answers what fits best, not what is nearest, so it is asked close by first, and further out only for want of enough.
    private func near(_ query: String, _ here: CLLocation) async throws -> [MKMapItem] {
        for across in [3_000.0, 12_000, 50_000] {
            let found = try await search(query, around: here, across: across, only: true)
            if found.count >= 5 { return found }
        }
        return try await search(query, around: here) // a place by its name, or an address, wherever it is
    }

    private func search(_ query: String, around: CLLocation?, across: Double = 20_000, only: Bool = false) async throws -> [MKMapItem] {
        let request = MKLocalSearch.Request()
        request.naturalLanguageQuery = query
        if let around {
            request.region = MKCoordinateRegion(center: around.coordinate, latitudinalMeters: across, longitudinalMeters: across)
            if only { request.regionPriority = .required }
        }
        do { return try await MKLocalSearch(request: request).start().mapItems } catch let error as MKError where error.code == .placemarkNotFound { return [] }
    }

    private func place(_ item: MKMapItem, from: CLLocation) -> Place {
        Place(name: item.name, address: item.address?.fullAddress, phone: item.phoneNumber, latitude: item.location.coordinate.latitude,
              longitude: item.location.coordinate.longitude, distanceMeters: item.location.distance(from: from).rounded())
    }
}
