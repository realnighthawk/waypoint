import EventKit
import Foundation

/// The person's reminders, through EventKit.
final class RemindersCapability: OnDevice, @unchecked Sendable {
    private let access = EventAccess(.reminder)
    private var store: EKEventStore { access.store }

    #if os(iOS)
    let name = "phone-reminders" // a name belongs to one device, and the person's Mac has the plain one
    #else
    let name = "reminders"
    #endif
    let title = "Reminders", symbol = "checklist"
    let summary = "Read, add, change and complete reminders."
    let privacyPane: String? = "Privacy_Reminders"
    var allowed: Bool { access.allowed }
    func ask() async -> Bool { await access.ask() }

    func run(_ tool: String, _ input: Data) async throws -> any Encodable {
        switch tool {
        case "list_lists": return store.calendars(for: .reminder).map { CalendarInfo(name: $0.title, account: $0.source.title, writable: $0.allowsContentModifications) }
        case "list_reminders": return try await reminders(Wire.decoder.decode(ReminderQuery.self, from: input))
        case "create_reminder":
            let change = try Wire.decoder.decode(ReminderChange.self, from: input)
            guard change.title != nil else { throw failed("title is required") }
            let reminder = EKReminder(eventStore: store)
            guard let into = try change.list.map(list(named:)) ?? store.defaultCalendarForNewReminders() else { throw failed("this device has no list for new reminders; name one") }
            reminder.calendar = into
            return try save(reminder, change)
        case "update_reminder":
            let change = try Wire.decoder.decode(ReminderChange.self, from: input)
            let reminder = try reminder(change.id)
            if let name = change.list { reminder.calendar = try list(named: name) }
            return try save(reminder, change)
        case "delete_reminder":
            let reminder = try reminder(Wire.decoder.decode(ReminderChange.self, from: input).id)
            let title = reminder.title ?? ""
            try store.remove(reminder, commit: true)
            return ["deleted": title]
        default: throw failed("no tool \(tool)")
        }
    }

    private func list(named name: String) throws -> EKCalendar {
        guard let found = store.calendars(for: .reminder).first(where: { $0.title.caseInsensitiveCompare(name) == .orderedSame }) else { throw failed("no list named \(name)") }
        return found
    }

    private func reminder(_ id: String?) throws -> EKReminder {
        guard let id else { throw failed("id is required") }
        guard let found = store.calendarItem(withIdentifier: id) as? EKReminder else { throw failed("no reminder \(id)") }
        return found
    }

    private func reminders(_ query: ReminderQuery) async throws -> [ReminderInfo] {
        let within = try query.list.map { [try list(named: $0)] }
        let which = query.completed == true
            ? store.predicateForCompletedReminders(withCompletionDateStarting: nil, ending: nil, calendars: within)
            : store.predicateForIncompleteReminders(withDueDateStarting: nil, ending: query.dueBefore, calendars: within)
        // Turned into plain values where they arrive: EventKit's own do not cross threads.
        let found: [ReminderInfo] = await withCheckedContinuation { done in
            store.fetchReminders(matching: which) { done.resume(returning: ($0 ?? []).map(ReminderInfo.init)) }
        }
        return found
            .filter { query.search.map($0.title.localizedCaseInsensitiveContains) ?? true }
            .sorted { ($0.due ?? .distantFuture, $0.title) < ($1.due ?? .distantFuture, $1.title) }
    }

    private func save(_ reminder: EKReminder, _ change: ReminderChange) throws -> ReminderInfo {
        if let title = change.title { reminder.title = title }
        if let notes = change.notes { reminder.notes = notes }
        if let completed = change.completed { reminder.isCompleted = completed }
        if let due = change.due {
            reminder.dueDateComponents = Calendar.current.dateComponents([.year, .month, .day, .hour, .minute, .timeZone], from: due)
            // A due time alone shows in the list but does not remind.
            reminder.alarms = [EKAlarm(absoluteDate: due)]
        }
        try store.save(reminder, commit: true)
        return ReminderInfo(reminder)
    }
}

struct ReminderQuery: Decodable { var list, search: String?; var dueBefore: Date?; var completed: Bool? }

struct ReminderChange: Decodable { var id, title, notes, list: String?; var due: Date?; var completed: Bool? }

struct ReminderInfo: Encodable, Sendable {
    let id, title, list: String
    let notes: String?
    let due: Date?
    let completed: Bool

    init(_ reminder: EKReminder) {
        (id, title, list) = (reminder.calendarItemIdentifier, reminder.title ?? "", reminder.calendar?.title ?? "")
        (notes, completed) = (reminder.notes, reminder.isCompleted)
        due = reminder.dueDateComponents.flatMap { Calendar.current.date(from: $0) }
    }
}

extension RemindersCapability {
    static let definitions = """
    [
      {"name":"list_lists","title":"List reminder lists","description":"The reminder lists on this device, with their account and whether reminders can be added.",
       "inputSchema":{"type":"object","properties":{}},"annotations":{"readOnlyHint":true}},
      {"name":"list_reminders","title":"List reminders","description":"Reminders still to do, soonest due first and those with no due time last; or with completed, the ones done.",
       "inputSchema":{"type":"object","properties":{
         "list":{"type":"string","description":"Only this list, by name."},"search":{"type":"string","description":"Only titles with this in them."},
         "due_before":{"type":"string","format":"date-time","description":"Only those due before this time."},"completed":{"type":"boolean"}}},
       "annotations":{"readOnlyHint":true}},
      {"name":"create_reminder","title":"Add a reminder","description":"Adds a reminder, to the default list unless one is named. With a due time, the device alerts then. Times are ISO 8601 with an offset.",
       "inputSchema":{"type":"object","required":["title"],"properties":{
         "title":{"type":"string"},"due":{"type":"string","format":"date-time"},"notes":{"type":"string"},"list":{"type":"string"}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":false}},
      {"name":"update_reminder","title":"Change a reminder","description":"Changes what is given and keeps the rest; completed marks it done or not.",
       "inputSchema":{"type":"object","required":["id"],"properties":{
         "id":{"type":"string"},"title":{"type":"string"},"due":{"type":"string","format":"date-time"},"notes":{"type":"string"},
         "list":{"type":"string"},"completed":{"type":"boolean"}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":true}},
      {"name":"delete_reminder","title":"Delete a reminder","description":"Deletes a reminder for good. To mark one done, change it instead.",
       "inputSchema":{"type":"object","required":["id"],"properties":{"id":{"type":"string"}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":true}}
    ]
    """
}
