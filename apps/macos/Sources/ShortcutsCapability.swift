import Foundation

/// The person's shortcuts, through macOS's own `shortcuts` command. macOS has no permission for running them, so the app keeps one: a shortcut
/// can do anything the person built it to.
final class ShortcutsCapability: Forbiddable, @unchecked Sendable {
    private static let setting = "shortcuts-allowed"
    private static let command = "/usr/bin/shortcuts"

    let name = "shortcuts", title = "Shortcuts", symbol = "square.2.layers.3d"
    let summary = "Run the shortcuts you have made."
    let privacyPane: String? = nil
    var allowed: Bool { UserDefaults.standard.bool(forKey: Self.setting) }
    func ask() async -> Bool {
        UserDefaults.standard.set(true, forKey: Self.setting)
        return true
    }
    func forbid() { UserDefaults.standard.set(false, forKey: Self.setting) }

    func run(_ tool: String, _ input: Data) async throws -> any Encodable {
        switch tool {
        case "list_shortcuts": return try await names()
        case "run_shortcut":
            let wanted = try Wire.decoder.decode(ShortcutRun.self, from: input)
            // By a name it knows: the command would read one that starts with a dash as an option.
            guard try await names().contains(wanted.name) else { throw failed("no shortcut named \(wanted.name)") }
            let folder = FileManager.default.temporaryDirectory.appending(path: "waypoint-\(UUID().uuidString)", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            defer { try? FileManager.default.removeItem(at: folder) }
            var arguments = ["run", wanted.name, "--output-path", folder.appending(path: "out").path, "--output-type", "public.plain-text"]
            if let text = wanted.input {
                let file = folder.appending(path: "in.txt")
                try Data(text.utf8).write(to: file)
                arguments += ["--input-path", file.path]
            }
            _ = try await Command.output(of: Self.command, arguments, within: .seconds(300))
            return ["output": (try? String(contentsOf: folder.appending(path: "out"), encoding: .utf8)) ?? ""]
        default: throw failed("no tool \(tool)")
        }
    }

    private func names() async throws -> [String] {
        try await Command.output(of: Self.command, ["list"], within: .seconds(30)).split(separator: "\n").map(String.init)
    }
}

struct ShortcutRun: Decodable { let name: String; var input: String? }

extension ShortcutsCapability {
    static let definitions = """
    [
      {"name":"list_shortcuts","title":"List shortcuts","description":"The names of the shortcuts on this Mac.",
       "inputSchema":{"type":"object","properties":{}},"annotations":{"readOnlyHint":true}},
      {"name":"run_shortcut","title":"Run a shortcut","description":"Runs one by its exact name and gives the text it outputs. It is stopped after five minutes; one that asks the person something waits for them at the Mac.",
       "inputSchema":{"type":"object","required":["name"],"properties":{"name":{"type":"string"},"input":{"type":"string","description":"Text to give the shortcut."}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":true}}
    ]
    """
}
