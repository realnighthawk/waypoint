import Foundation

/// Something on the device the person allows, as the app shows it: what it is called, whether the person has allowed it, and how to ask
/// them. A capability of the app's, or the interface (ADR 0015).
protocol Permitted: Sendable {
    /// The connection's name in the Hub, and the prefix of its tools.
    var name: String { get }
    var title: String { get }
    var symbol: String { get }
    var summary: String { get }
    var allowed: Bool { get }
    /// Asks the person. False if they refused, or had before.
    func ask() async -> Bool
    /// Where in System Settings a refusal is changed.
    var privacyPane: String? { get }
}

/// A capability of the app's, as it offers it: its tools and how each runs.
protocol OnDevice: Permitted, Capability {
    /// Its tools, a JSON array of MCP definitions.
    static var definitions: String { get }
    func run(_ tool: String, _ input: Data) async throws -> any Encodable
    /// Runs one for `caller`: for a capability that says who asked. Most need not.
    func run(_ tool: String, _ input: Data, for caller: Caller) async throws -> any Encodable
}

/// One whose permission the app keeps itself, so the app can take it back too. The others are macOS's to take back, in System Settings.
protocol Forbiddable: OnDevice {
    func forbid()
}

extension OnDevice {
    private var refusal: String { "Waypoint is not allowed to use \(title) on this device; allow it in the Waypoint app" }

    func tools() throws -> String {
        guard allowed else { throw CapabilityError.Unavailable(reason: refusal) }
        return Self.definitions
    }

    func run(_ tool: String, _ input: Data, for caller: Caller) async throws -> any Encodable { try await run(tool, input) }

    func call(tool: String, arguments: String, caller: Caller) async throws -> [ContentBlock] {
        // Asked each time: a permission can be taken away while agents still see the tools.
        guard allowed else { throw CapabilityError.Failed(reason: refusal) }
        do {
            let answer: any Encodable = try await run(tool, Data(arguments.utf8), for: caller)
            // An image or a recording goes as it is; anything else as its JSON, in words.
            if let media = answer as? Media { return media.content }
            return [.text(text: String(decoding: try Wire.encoder.encode(answer), as: UTF8.self))]
        } catch let error as CapabilityError {
            throw error
        } catch let error as DecodingError {
            throw CapabilityError.Failed(reason: Wire.explain(error))
        } catch {
            throw CapabilityError.Failed(reason: error.localizedDescription)
        }
    }

    func about(tool: String, arguments: String) throws -> String? { nil }

    /// Most capabilities do not know their own changes, so a follow calls them over and over instead (ADR 0006).
    func watch(tool: String, arguments: String, changes: Changes) throws -> Bool { false }

    func offer(on mac: String) -> Offer { Offer(name: name, displayName: title, description: "\(summary) On \(mac).", capability: self) }
}

func failed(_ reason: String) -> CapabilityError { .Failed(reason: reason) }

/// An answer of images, recordings or words, as it goes to the agent (ADR 0012): what a capability's `run` returns for them. Never encoded.
struct Media: Encodable {
    let content: [ContentBlock]
    init(_ content: ContentBlock...) { self.content = content }
    init(_ content: [ContentBlock]) { self.content = content }
    static func jpeg(_ data: Data) -> ContentBlock { .image(data: data, mimeType: "image/jpeg") }
    func encode(to encoder: any Encoder) throws { throw EncodingError.invalidValue(content, .init(codingPath: [], debugDescription: "media goes as it is")) }
}
