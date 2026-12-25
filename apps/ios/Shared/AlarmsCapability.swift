import AlarmKit
import Foundation
import SwiftUI

/// Alarms of this app's own, which ring like the Clock's, also over silence and a Focus. iOS shows no app the Clock's.
final class AlarmsCapability: OnDevice {
    let name = "alarms"
    let title = "Alarms"
    let symbol = "alarm"
    let summary = "Set and cancel alarms and timers."
    let privacyPane: String? = nil

    static let definitions = """
    [{"name":"set_alarm","title":"Set an alarm or timer",
      "description":"Sets an alarm that rings on this phone, even on silent. Give exactly one of: at, for one moment; minutes, for a timer; or time, for a time of day, once or on some days of every week.",
      "inputSchema":{"type":"object","properties":{
        "label":{"type":"string","description":"What it is for, shown when it rings"},
        "at":{"type":"string","format":"date-time","description":"ISO 8601 with an offset"},
        "minutes":{"type":"number","exclusiveMinimum":0,"maximum":1440,"description":"From now"},
        "time":{"type":"string","pattern":"^([01][0-9]|2[0-3]):[0-5][0-9]$","description":"24-hour, where the phone is, such as 07:00"},
        "days":{"type":"array","items":{"type":"string","enum":["mon","tue","wed","thu","fri","sat","sun"]},"description":"With time: the days it repeats on. Without them it rings once, at the next such time"}},
        "required":["label"],"additionalProperties":false},
      "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":false}},
     {"name":"list_alarms","title":"List alarms","description":"The alarms and timers set through Waypoint that are still to ring. The Clock app's own are not among them: no app may see those.",
      "inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true,"openWorldHint":false}},
     {"name":"cancel_alarm","title":"Cancel an alarm","description":"Cancels one that was set through Waypoint, by its id.",
      "inputSchema":{"type":"object","properties":{"id":{"type":"string"}},"required":["id"],"additionalProperties":false},
      "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":false}}]
    """

    struct Wanted: Decodable { let label: String; var at: Date?; var minutes: Double?; var time: String?; var days: [String]? }
    /// What AlarmKit does not give back: it knows an alarm by its id.
    struct Kept: Codable, Equatable { let id: UUID; let label: String; var at: Date?; var time: String?; var days: [String]? }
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
            return alarm
        case "list_alarms":
            let set = Set(try alarms.alarms.map(\.id))
            Self.kept.removeAll { !set.contains($0.id) } // rang, or was stopped
            return Self.kept
        case "cancel_alarm":
            let id = try Wire.decoder.decode(Ref.self, from: input).id
            guard let alarm = Self.kept.first(where: { $0.id == id }) else { throw failed("no alarm \(id) was set through Waypoint") }
            try alarms.cancel(id: id)
            Self.kept.removeAll { $0.id == id }
            return ["cancelled": alarm.label]
        default: throw failed("no tool named \(tool)")
        }
    }

    private static var kept: [Kept] {
        get { Station.choices.data(forKey: "alarms").flatMap { try? JSONDecoder().decode([Kept].self, from: $0) } ?? [] }
        set { Station.choices.set(try? JSONEncoder().encode(newValue), forKey: "alarms") }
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
        (alarm.time, alarm.days) = (time, wanted.days)
        return (.relative(.init(time: .init(hour: hour, minute: minute), repeats: days.isEmpty ? .never : .weekly(days))), alarm)
    }
}
