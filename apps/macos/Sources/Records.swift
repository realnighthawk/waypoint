import Foundation
import Observation

/// What this device's Pilot knows, as its app shows it: the call log, the connections with their tools, and the agents that called.
@MainActor @Observable
final class Records {
    private(set) var calls: [Call] = []
    private(set) var connections: [Connection] = []
    private(set) var tools: [Tool] = []
    private(set) var usage: [Usage] = []
    private(set) var moreCalls = false
    private(set) var problem: String?

    /// Asks Pilot's own API.
    typealias Ask = @MainActor (_ method: String, _ path: String, _ body: String?) async throws -> String
    @ObservationIgnored private let ask: Ask
    private static let page = 100

    init(ask: @escaping Ask) { self.ask = ask }

    /// Reads everything again. Calls already read stay: only the newer ones are added at the top.
    func refresh() async {
        do {
            let newest: [Call] = try await items("/api/calls?limit=\(Self.page)")
            if let known = calls.first?.id, newest.contains(where: { $0.id == known }) {
                calls.insert(contentsOf: newest.prefix { $0.id > known }, at: 0)
            } else {
                (calls, moreCalls) = (newest, newest.count == Self.page)
            }
            connections = try await items("/api/connections")
            tools = try await items("/api/tools")
            usage = try await items("/api/usage")
            problem = nil
        } catch {
            problem = error.localizedDescription
        }
    }

    func readOlder() async {
        guard moreCalls, let last = calls.last else { return }
        do {
            let older: [Call] = try await items("/api/calls?limit=\(Self.page)&before=\(last.id)")
            // Asked twice at once, the second brings the same page.
            calls += older.filter { $0.id < (calls.last?.id ?? .max) }
            moreCalls = older.count == Self.page
        } catch { problem = error.localizedDescription }
    }

    func set(_ tool: Tool, on: Bool) async {
        struct Change: Encodable { let connection: String; let tools: [String: Bool] }
        await change("POST", "/api/tool-switches", Change(connection: tool.connection, tools: [tool.tool: on]))
    }

    func set(_ connection: Connection, on: Bool) async {
        await change("PATCH", "/api/connections/\(connection.name)", ["enabled": on])
    }

    private func change(_ method: String, _ path: String, _ body: some Encodable) async {
        do {
            _ = try await ask(method, path, String(decoding: try JSONEncoder().encode(body), as: UTF8.self))
        } catch { problem = error.localizedDescription }
        await refresh()
    }

    var agents: [Agent] {
        Dictionary(grouping: usage.flatMap { used in used.agents.map { ($0, used.connection) } }, by: \.0).map { id, uses in
            Agent(id: id, connections: uses.map(\.1).sorted(), lastCall: calls.first { $0.agent == id }?.at)
        }
        .sorted { ($0.lastCall ?? .distantPast, $1.name) > ($1.lastCall ?? .distantPast, $0.name) }
    }

    private func items<Item: Decodable>(_ path: String) async throws -> [Item] {
        try Wire.decoder.decode(Listed<Item>.self, from: Data(try await ask("GET", path, nil).utf8)).items
    }
}

private struct Listed<Item: Decodable>: Decodable { let items: [Item] }

struct Call: Decodable, Identifiable, Equatable {
    let id: Int
    let at: Date
    let connection, tool: String
    let agent: String?
    let ok, denied: Bool
    /// What a failed call said.
    let error: String?
    /// What it was about, if the capability says.
    let detail: String?
    var why: String { error ?? (denied ? "A rule in the Hub denies this agent" : "") }

    enum Outcome: String, CaseIterable { case ran = "Ran", failed = "Failed", denied = "Denied" }
    var outcome: Outcome { denied ? .denied : ok ? .ran : .failed }
    /// No agent is the person, in an app that signs in as them.
    var by: String { agent.map(Agent.name(of:)) ?? "You" }
}

struct Connection: Decodable, Identifiable {
    let name, displayName, status, description: String
    let lastError: String?
    let enabled: Bool
    var id: String { name }
}

struct Tool: Decodable, Identifiable {
    let connection, tool: String
    let title, description: String?
    let enabled: Bool
    let annotations: Annotations?
    struct Annotations: Decodable { let readOnlyHint: Bool? }
    var id: String { "\(connection)/\(tool)" }
}

struct Usage: Decodable { let connection: String; let agents: [String] }

/// What this Mac is following for an agent now (ADR 0006), as Pilot says it.
struct Following: Decodable, Equatable {
    let id: String
    /// `<connection>__<tool>`, as the server names it.
    let tool: String
    /// What it was asked for, in words. Never what was typed.
    let detail: String?
    /// How long it may run at most.
    let seconds: Int

    var said: String { detail ?? tool.replacingOccurrences(of: "__", with: ": ") }
}

/// An agent's ask to do something on this Mac, waiting for the person to accept it (ADR 0006), as Pilot says it.
struct Asking: Decodable, Equatable {
    let id: String
    /// `"follow"` or `"progress"`: what the agent asked to do.
    let mode: String
    /// For a follow: `<connection>__<tool>`. Empty for progress.
    let tool: String
    /// What it was asked for, in words. Never what was typed.
    let detail: String?
    /// How long it may run at most, once accepted.
    let seconds: Int
    /// Which agent asked, so the person sees who asks. Null when it is unknown.
    let agent: String?

    var said: String { detail ?? tool.replacingOccurrences(of: "__", with: ": ") }
    var isProgress: Bool { mode == "progress" }
}

/// An agent's progress showing on this Mac now, as Pilot says it (ADR 0006).
struct Progress: Decodable, Equatable {
    let id: String
    /// The latest step the agent sent. Null until the first arrives.
    let text: String?
    /// How long it may run at most.
    let seconds: Int
}

extension InUse {
    var sentence: String { "\(agent.map(Agent.name(of:)) ?? "You"): \(detail ?? "\(connection), \(tool)")" }
}

/// An agent that has called this device, by the id Tower verified.
struct Agent: Identifiable {
    let id: String
    let connections: [String]
    let lastCall: Date?
    var name: String { Self.name(of: id) }

    /// The readable part of an id: `…/oauth/some-app-client.json` is some-app, a workload beside Tower is the workspace, and a client
    /// that an agent publishes under its own address is that address: `https://agent.example/oauth/client.json` is agent.example.
    nonisolated static func name(of id: String) -> String {
        if id.hasPrefix("system:serviceaccount:") { return "Your workspace" }
        let last = id.split(whereSeparator: { "/:".contains($0) }).last.map(String.init) ?? id
        if last.hasSuffix("-client.json"), last != "public-client.json" { return String(last.dropLast("-client.json".count)) }
        return id.hasPrefix("https://") ? URL(string: id)?.host() ?? last : last
    }
}
