import ActivityKit
import AppIntents
import Foundation

/// The sign that a session runs on this phone, on the Lock Screen and in the Dynamic Island (ADR 0006 decision 2). A sign, not a
/// connection: what keeps the session going is the app's own background location.
struct SessionActivity: ActivityAttributes {
    /// Who asked, in words.
    let by: String
    /// What is followed, in words.
    let what: String
    /// When it ends by itself.
    let endsAt: Date
    /// What it follows, as a symbol.
    let symbol: String

    /// Nothing changes while it shows: the time left is drawn from `endsAt`.
    struct ContentState: Codable, Hashable {}
}

/// The Stop on the sign. iOS runs it in the app, which ends the session as its own Stop does.
struct StopSession: LiveActivityIntent {
    static let title: LocalizedStringResource = "Stop"
    static let description = IntentDescription("Stop what an agent is following on this phone.")

    /// Set by the app. A widget never runs this: iOS gives a Live Activity's intent to the app.
    @MainActor static var stop: @MainActor @Sendable () async -> Void = {}

    @MainActor
    func perform() async throws -> some IntentResult {
        await Self.stop()
        return .result()
    }
}
