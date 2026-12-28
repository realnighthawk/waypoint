import Foundation
import Observation

/// What this device's Pilot knows, as its app shows it: the call log, the connections with their tools, and the agents that called. Pilot
/// says it in the app's own types, with its words (ADR 0013).
@MainActor @Observable
final class Records {
    private(set) var calls: [CallRecord] = []
    private(set) var connections: [ConnectionRecord] = []
    private(set) var tools: [ToolRecord] = []
    private(set) var usage: [UsageRecord] = []
    private(set) var moreCalls = false
    private(set) var problem: String?

    /// This device's Pilot, while it runs.
    @ObservationIgnored private let pilot: @MainActor () -> Pilot?
    private static let page: UInt32 = 100

    init(pilot: @escaping @MainActor () -> Pilot?) { self.pilot = pilot }

    /// Reads everything again. Calls already read stay: only the newer ones are added at the top.
    func refresh() async {
        do {
            let pilot = try running()
            let newest = try await pilot.calls(limit: Self.page, before: nil)
            if let known = calls.first?.id, newest.contains(where: { $0.id == known }) {
                calls.insert(contentsOf: newest.prefix { $0.id > known }, at: 0)
            } else {
                (calls, moreCalls) = (newest, newest.count == Self.page)
            }
            connections = try await pilot.connections()
            tools = try await pilot.tools()
            usage = try await pilot.usage()
            problem = nil
        } catch {
            problem = error.localizedDescription
        }
    }

    func readOlder() async {
        guard moreCalls, let last = calls.last else { return }
        do {
            let older = try await running().calls(limit: Self.page, before: last.id)
            // Asked twice at once, the second brings the same page.
            calls += older.filter { $0.id < (calls.last?.id ?? .max) }
            moreCalls = older.count == Self.page
        } catch { problem = error.localizedDescription }
    }

    func set(_ tool: ToolRecord, on: Bool) async {
        await change { try await $0.setTool(connection: tool.connection, tool: tool.tool, on: on) }
    }

    func set(_ connection: ConnectionRecord, on: Bool) async {
        await change { try await $0.setConnection(name: connection.name, on: on) }
    }

    private func change(_ change: (Pilot) async throws -> Void) async {
        do { try await change(try running()) } catch { problem = error.localizedDescription }
        await refresh()
    }

    private func running() throws -> Pilot {
        guard let pilot = pilot() else { throw failed("Waypoint is not running") }
        return pilot
    }

    var agents: [Agent] {
        Dictionary(grouping: usage.flatMap { used in used.agents.map { ($0, used.connection) } }, by: \.0).map { id, uses in
            Agent(id: id, connections: uses.map(\.1).sorted(), lastCall: calls.first { $0.agent == id }?.at)
        }
        .sorted { ($0.lastCall ?? .distantPast, $1.name) > ($1.lastCall ?? .distantPast, $0.name) }
    }
}

extension CallRecord: Identifiable {}
extension ConnectionRecord: Identifiable { public var id: String { name } }
extension ToolRecord: Identifiable { public var id: String { "\(connection)/\(tool)" } }

extension CallOutcome: CaseIterable {
    public static let allCases: [CallOutcome] = [.ran, .failed, .denied]
    var title: String { switch self { case .ran: "Ran"; case .failed: "Failed"; case .denied: "Denied" } }
}

/// An agent that has called this device, by the id Tower verified.
struct Agent: Identifiable {
    let id: String
    let connections: [String]
    let lastCall: Date?
    /// The agent's name for the person, as Pilot makes it.
    var name: String { agentName(id: id) }
}
