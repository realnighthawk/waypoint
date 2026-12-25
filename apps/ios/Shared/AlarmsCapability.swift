import AlarmKit
import Foundation
import SwiftUI

/// Alarms of this app's own, set without a tap. They ring like the Clock's, also over silence and a Focus, but are listed only here: iOS keeps the
/// Clock's to itself, and those are offered by ActionsCapability instead.
final class AlarmsCapability: OnDevice {
    let name = "alarms"
    let title = "Waypoint Alarms"
    let symbol = "alarm"
    let summary = "Alarms and timers set without a tap. They are listed here, not in Clock."
    let privacyPane: String? = nil

    static let definitions = """
    [{"name":"set_alarm","title":"Set a Waypoint alarm, without a tap",
      "description":"Sets an alarm or timer at once, with no tap, also while the phone is locked. It rings even on silent. For when the person isn't there to tap (you run on a schedule, say), asks for no tap, or wants a timer or an alarm that repeats. When they ask you for a single alarm themselves, use add_clock_alarm if you have it, and never both for one alarm. It is NOT in the Clock app: tell them it is in the Waypoint app, where they can cancel it. Give exactly one of: at, for one moment; minutes, for a timer; or time, for a time of day, once or on some days of every week.",
      "inputSchema":{"type":"object","properties":{
        "label":{"type":"string","description":"What it is for, shown when it rings"},
        "at":{"type":"string","format":"date-time","description":"ISO 8601 with an offset"},
        "minutes":{"type":"number","exclusiveMinimum":0,"maximum":1440,"description":"From now"},
        "time":{"type":"string","pattern":"^([01][0-9]|2[0-3]):[0-5][0-9]$","description":"24-hour, where the phone is, such as 07:00"},
        "days":{"type":"array","items":{"type":"string","enum":["mon","tue","wed","thu","fri","sat","sun"]},"description":"With time: the days it repeats on. Without them it rings once, at the next such time"}},
        "required":["label"],"additionalProperties":false},
      "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":false}},
     {"name":"list_alarms","title":"List Waypoint alarms","description":"The alarms and timers from set_alarm that are still to ring, by any agent. Look here before setting one again. None of the Clock app's are among them, nor those from add_clock_alarm: no app may see those, so never say that these are all the alarms the person has.",
      "inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true,"openWorldHint":false}},
     {"name":"cancel_alarm","title":"Cancel a Waypoint alarm","description":"Cancels one from list_alarms, by its id. One in the Clock app only the person can cancel, there.",
      "inputSchema":{"type":"object","properties":{"id":{"type":"string"}},"required":["id"],"additionalProperties":false},
      "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":false}}]
    """

    struct Wanted: Decodable { let label: String; var at: Date?; var minutes: Double?; var time: String?; var days: [String]? }
    /// What AlarmKit does not give back: it knows an alarm by its id.
    struct Kept: Codable, Equatable, Identifiable {
        let id: UUID; let label: String; var at: Date?; var time: String?; var days: [String]?
        /// The next time it rings.
        func next(after now: Date) -> Date? {
            if let at { return at > now ? at : nil }
            guard let parts = time?.split(separator: ":").compactMap({ Int($0) }), parts.count == 2 else { return nil }
            return (days ?? []).compactMap { AlarmsCapability.weekdays.firstIndex(of: $0) }.compactMap {
                Calendar.current.nextDate(after: now, matching: DateComponents(hour: parts[0], minute: parts[1], weekday: $0 + 1), matchingPolicy: .nextTime)
            }.min()
        }
        /// When it rings, for the person.
        var when: String {
            if let at { return at.formatted(date: Calendar.current.isDateInToday(at) ? .omitted : .abbreviated, time: .shortened) }
            return "\(time.flatMap(ActionsCapability.clock) ?? ""), \((days ?? []).map(\.capitalized).formatted(.list(type: .and, width: .narrow)))"
        }
    }
    private struct Listed: Encodable { let alarms: [Kept]; let app = "Waypoint, not Clock" }
    private struct Made: Encodable { let set: Kept; let app = "Waypoint, not Clock" }
    private struct Ref: Decodable { let id: UUID }
    private struct Nothing: AlarmMetadata {}

    /// iOS tells an extension that it isn't authorized, so there it goes by what the app last saw. A permission taken away since fails the call.
    var allowed: Bool { Station.isExtension ? Station.allowed.contains(name) : AlarmManager.shared.authorizationState == .authorized }
    func ask() async -> Bool { (try? await AlarmManager.shared.requestAuthorization()) == .authorized }

    func about(tool: String, arguments: String) throws -> String? {
        switch tool {
        case "set_alarm": (try? Wire.decoder.decode(Wanted.self, from: Data(arguments.utf8))).map { "an alarm, “\(Self.short($0.label))”" }
        case "cancel_alarm": (try? Wire.decoder.decode(Ref.self, from: Data(arguments.utf8))).flatMap { ref in Self.kept.first { $0.id == ref.id } }.map { "the alarm “\($0.label)”" } ?? "an alarm"
        default: "your alarms"
        }
    }

    func run(_ tool: String, _ input: Data) async throws -> any Encodable {
        let alarms = AlarmManager.shared
        switch tool {
        case "set_alarm":
            let wanted = try Wire.decoder.decode(Wanted.self, from: input)
            let (schedule, alarm) = try Self.plan(wanted, now: .now)
            let look = AlarmAttributes<Nothing>(
                presentation: AlarmPresentation(alert: .init(title: "\(alarm.label)", stopButton: AlarmButton(text: "Stop", textColor: .white, systemImageName: "stop.circle"))), tintColor: .yellow)
            _ = try await alarms.schedule(id: alarm.id, configuration: .alarm(schedule: schedule, attributes: look))
            Self.kept.append(alarm)
            return Made(set: alarm)
        case "list_alarms":
            return Listed(alarms: try Self.waiting())
        case "cancel_alarm":
            let id = try Wire.decoder.decode(Ref.self, from: input).id
            guard let alarm = Self.kept.first(where: { $0.id == id }) else { throw failed("no alarm \(id) was set through Waypoint") }
            try Self.cancel(id)
            return ["cancelled": alarm.label]
        default: throw failed("no tool named \(tool)")
        }
    }

    static let weekdays = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"] // as Calendar counts them

    /// The next to ring, by what is kept: a widget may not ask AlarmKit.
    static func next(after now: Date) -> (alarm: Kept, at: Date)? {
        kept.compactMap { alarm in alarm.next(after: now).map { (alarm, $0) } }.min { $0.1 < $1.1 }
    }

    private static var kept: [Kept] {
        get { Station.choices.data(forKey: "alarms").flatMap { try? JSONDecoder().decode([Kept].self, from: $0) } ?? [] }
        set { Station.choices.set(try? JSONEncoder().encode(newValue), forKey: "alarms"); Station.redraw() }
    }

    /// Those still to ring, soonest first and the repeating ones last.
    static func waiting() throws -> [Kept] {
        let set = Set(try AlarmManager.shared.alarms.map(\.id))
        if kept.contains(where: { $0.at.map { $0 < .now } ?? false }) { kept.removeAll { $0.at.map { $0 < .now } ?? false } }
        return kept.filter { set.contains($0.id) }.sorted { ($0.at ?? .distantFuture) < ($1.at ?? .distantFuture) }
    }

    static func cancel(_ id: UUID) throws {
        try AlarmManager.shared.cancel(id: id)
        kept.removeAll { $0.id == id }
    }

    private static func short(_ label: String) -> String { label.count > 60 ? label.prefix(59) + "…" : label }

    static func plan(_ wanted: Wanted, now: Date) throws -> (Alarm.Schedule, Kept) {
        guard [wanted.at != nil, wanted.minutes != nil, wanted.time != nil].filter(\.self).count == 1 else { throw failed("give exactly one of at, minutes and time") }
        var alarm = Kept(id: UUID(), label: short(wanted.label))
        guard let time = wanted.time else {
            guard wanted.days == nil else { throw failed("days goes with time") }
            if let minutes = wanted.minutes, !(minutes > 0 && minutes <= 1440) { throw failed("minutes takes more than 0 and at most 1440; for later, use at") }
            let at = wanted.at ?? now.addingTimeInterval(wanted.minutes! * 60)
            guard at > now else { throw failed("that time has passed; the phone's clock says \(now.formatted(.iso8601))") }
            alarm.at = at
            return (.fixed(at), alarm)
        }
        guard let parts = time.wholeMatch(of: /([01][0-9]|2[0-3]):([0-5][0-9])/), let hour = Int(parts.1), let minute = Int(parts.2) else { throw failed("time takes hours and minutes, such as 07:00") }
        let known: [String: Locale.Weekday] = ["mon": .monday, "tue": .tuesday, "wed": .wednesday, "thu": .thursday, "fri": .friday, "sat": .saturday, "sun": .sunday]
        let days = try (wanted.days ?? []).map { day in
            guard let found = known[day] else { throw failed("days takes mon, tue, wed, thu, fri, sat and sun") }
            return found
        }
        guard !days.isEmpty else {
            let next = Calendar.current.nextDate(after: now, matching: DateComponents(hour: hour, minute: minute), matchingPolicy: .nextTime)!
            alarm.at = next
            return (.fixed(next), alarm)
        }
        (alarm.time, alarm.days) = (time, wanted.days)
        return (.relative(.init(time: .init(hour: hour, minute: minute), repeats: .weekly(days))), alarm)
    }
}
