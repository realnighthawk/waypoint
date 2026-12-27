import Foundation

/// How a capability's arguments and answers are written: snake_case JSON, and times in ISO 8601 with their offset.
enum Wire {
    static var encoder: JSONEncoder {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        encoder.outputFormatting = [.withoutEscapingSlashes, .sortedKeys]
        encoder.dateEncodingStrategy = .custom { date, to in
            // In this Mac's own time, which is how the person speaks of it.
            var container = to.singleValueContainer()
            try container.encode(date.ISO8601Format(.init(timeZoneSeparator: .colon, timeZone: .current)))
        }
        return encoder
    }

    static var decoder: JSONDecoder {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        decoder.dateDecodingStrategy = .custom { from in
            let container = try from.singleValueContainer()
            let text = try container.decode(String.self)
            for style in [Date.ISO8601FormatStyle(), Date.ISO8601FormatStyle(includingFractionalSeconds: true)] {
                if let date = try? style.parse(text) { return date }
            }
            throw DecodingError.dataCorruptedError(in: container, debugDescription: "\(text) is not a time like 2026-01-31T09:00:00-08:00")
        }
        return decoder
    }

    /// What was wrong with the arguments, in words an agent can act on.
    static func explain(_ error: DecodingError) -> String {
        func at(_ path: [any CodingKey]) -> String { path.map(\.stringValue).joined(separator: ".") }
        switch error {
        case .keyNotFound(let key, _): return "\(key.stringValue) is required"
        case .typeMismatch(_, let context), .valueNotFound(_, let context): return "\(at(context.codingPath)) has the wrong type"
        case .dataCorrupted(let context): return "\(at(context.codingPath)): \(context.debugDescription)"
        @unknown default: return error.localizedDescription
        }
    }
}

/// Signing in is Pilot's own API (ADR 0009): the same calls the Hub makes through Tower, so the app and the Hub see one state.
extension Pilot {
    /// The address to open for the person to sign in. It returns them to the app's own scheme.
    func signIn() async throws -> String {
        struct Begun: Decodable { let url: String }
        return try JSONDecoder().decode(Begun.self, from: Data(try await request(method: "POST", path: "/api/sign-in", body: nil).utf8)).url
    }

    /// Takes the whole address the browser returned with; Pilot then links.
    func finishSignIn(returned: String) async throws {
        let body = String(decoding: try JSONEncoder().encode(["returned": returned]), as: UTF8.self)
        _ = try await request(method: "POST", path: "/api/sign-in/finish", body: body)
    }

    /// Forgets the sign-in. Drop this Pilot after it: a link that is open stays until then.
    func signOut() async throws {
        _ = try await request(method: "DELETE", path: "/api/sign-in", body: nil)
    }

    /// Who is signed in, as their provider names them.
    func account() async throws -> String? {
        struct Stands: Decodable { let account: String? }
        return try JSONDecoder().decode(Stands.self, from: Data(try await request(method: "GET", path: "/api/sign-in", body: nil).utf8)).account
    }
}
