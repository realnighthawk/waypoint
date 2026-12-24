import Foundation

/// Another app's own scripting interface, spoken in JavaScript through macOS's `osascript`. macOS asks the person the first time an app is used.
enum AppScript {
    /// Runs the script's `run(arguments)` and gives what it returns. What an agent asks for goes in as arguments, never as part of the script.
    static func run(_ script: String, _ arguments: [String], app: String, within limit: Duration) async throws -> String {
        do {
            return try await Command.output(of: "/usr/bin/osascript", ["-l", "JavaScript", "-e", script] + arguments, within: limit)
        } catch CapabilityError.Failed(let said) { throw failed(explain(said, app: app)) }
    }

    static func answer<Answer: Decodable>(_: Answer.Type, _ script: String, _ arguments: [String], app: String, within limit: Duration) async throws -> Answer {
        try Wire.decoder.decode(Answer.self, from: Data(try await run(script, arguments, app: app, within: limit).utf8))
    }

    /// What went wrong, in words the person can act on.
    static func explain(_ said: String, app: String) -> String {
        if said.contains("Allow JavaScript from Apple Events") { return "Chrome does not let pages be read yet: in Chrome’s menu bar, turn on View > Developer > Allow JavaScript from Apple Events" }
        if said.contains("-1743") { return "macOS does not let Waypoint use \(app); allow it in System Settings > Privacy & Security > Automation" }
        // `execution error: Error: Error: no tab 5 (-2700)`
        return said.replacing(/^.*execution error: (Error: )*/, with: "").replacing(/\s\(-?\d+\)$/, with: "")
    }
}

/// The part of a long text an answer holds, and where to read on from.
struct Part: Equatable {
    static let limit = 20_000
    let text: String
    let next: Int?

    init(of whole: String, from start: Int, limit: Int = Part.limit) {
        let rest = whole.dropFirst(max(0, start))
        text = String(rest.prefix(limit))
        next = rest.count > limit ? max(0, start) + limit : nil
    }
}
