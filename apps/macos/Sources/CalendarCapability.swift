import EventKit
import Foundation

/// The person's calendars, through EventKit. The system asks them once, for this app; with no permission there are no tools.
final class CalendarCapability: OnDevice, @unchecked Sendable {
    private let access = EventAccess(.event)
    private var store: EKEventStore { access.store }

    #if os(iOS)
    let name = "phone-calendar" // a name belongs to one device, and the person's Mac has the plain one
    #else
    let name = "calendar"
    #endif
    let title = "Calendar", symbol = "calendar"
    let summary = "Read, add and change events."
    let privacyPane: String? = "Privacy_Calendars"
    var allowed: Bool { access.allowed }
    func ask() async -> Bool { await access.ask() }

    func run(_ tool: String, _ input: Data) async throws -> any Encodable {
        switch tool {
        case "list_calendars": return calendars()
        case "list_events": return try events(Wire.decoder.decode(EventQuery.self, from: input))
        case "create_event": return try create(Wire.decoder.decode(EventChange.self, from: input))
        case "update_event": return try update(Wire.decoder.decode(EventChange.self, from: input))
        case "delete_event": return try delete(Wire.decoder.decode(EventRef.self, from: input))
        default: throw failed("no tool \(tool)")
        }
    }

    private func calendars() -> [CalendarInfo] {
        store.calendars(for: .event).map { .init(name: $0.title, account: $0.source.title, writable: $0.allowsContentModifications) }
    }

    private func calendar(named name: String) throws -> EKCalendar {
        let found = store.calendars(for: .event).filter { $0.title.caseInsensitiveCompare(name) == .orderedSame }
        guard let first = found.first else { throw failed("no calendar named \(name)") }
        return found.first(where: \.allowsContentModifications) ?? first
    }

    private func events(_ query: EventQuery) throws -> [EventInfo] {
        try query.check()
        let within = try query.calendar.map { name in
            let named = store.calendars(for: .event).filter { $0.title.caseInsensitiveCompare(name) == .orderedSame }
            guard !named.isEmpty else { throw failed("no calendar named \(name)") }
            return named
        }
        let found = store.events(matching: store.predicateForEvents(withStart: query.start, end: query.end, calendars: within))
        return found
            .filter { event in
                guard let text = query.search, !text.isEmpty else { return true }
                return [event.title, event.location, event.notes].contains { $0?.localizedCaseInsensitiveContains(text) ?? false }
            }
            .sorted { $0.startDate < $1.startDate }
            .map(EventInfo.init)
    }

    /// One occurrence: a repeating event has one id for all of them, told apart by when they start.
    private func event(_ ref: EventRef) throws -> EKEvent {
        guard let first = store.event(withIdentifier: ref.id) else { throw failed("no event \(ref.id)") }
        guard let start = ref.occurrence, first.startDate != start else { return first }
        let near = store.predicateForEvents(withStart: start.addingTimeInterval(-1), end: start.addingTimeInterval(1), calendars: [first.calendar])
        guard let that = store.events(matching: near).first(where: { $0.eventIdentifier == ref.id && $0.startDate == start }) else {
            throw failed("event \(ref.id) has no occurrence at that time")
        }
        return that
    }

    private func create(_ change: EventChange) throws -> EventInfo {
        guard let title = change.title, let start = change.start, let end = change.end else {
            throw failed("title, start and end are required")
        }
        let event = EKEvent(eventStore: store)
        guard let into = try change.calendar.map(calendar(named:)) ?? store.defaultCalendarForNewEvents else {
            throw failed("this device has no calendar for new events; name one")
        }
        event.calendar = into
        (event.title, event.startDate, event.endDate) = (title, start, end)
        return try save(event, change)
    }

    private func update(_ change: EventChange) throws -> EventInfo {
        guard let id = change.id else { throw failed("id is required") }
        let event = try event(EventRef(id: id, occurrence: change.occurrence))
        if let title = change.title { event.title = title }
        if let start = change.start {
            // Moved, it keeps its length unless told otherwise.
            let length = event.endDate.timeIntervalSince(event.startDate)
            (event.startDate, event.endDate) = (start, start.addingTimeInterval(length))
        }
        if let end = change.end { event.endDate = end }
        if let name = change.calendar { event.calendar = try calendar(named: name) }
        return try save(event, change)
    }

    private func save(_ event: EKEvent, _ change: EventChange) throws -> EventInfo {
        if let allDay = change.allDay { event.isAllDay = allDay }
        if let location = change.location { event.location = location }
        if let notes = change.notes { event.notes = notes }
        guard event.endDate >= event.startDate else { throw failed("the event ends before it starts") }
        // This occurrence only: an agent changes a whole series by changing each.
        try store.save(event, span: .thisEvent, commit: true)
        return EventInfo(event)
    }

    private func delete(_ ref: EventRef) throws -> [String: String] {
        let event = try event(ref)
        let title = event.title ?? ""
        try store.remove(event, span: .thisEvent, commit: true)
        return ["deleted": title]
    }
}

struct CalendarInfo: Encodable { let name, account: String; let writable: Bool }

struct EventInfo: Encodable {
    let id: String?
    let title, calendar: String
    let start, end: Date
    let allDay, repeats: Bool
    let location, notes: String?

    init(_ event: EKEvent) {
        id = event.eventIdentifier
        title = event.title ?? ""
        calendar = event.calendar?.title ?? ""
        (start, end) = (event.startDate, event.endDate)
        (allDay, repeats) = (event.isAllDay, event.hasRecurrenceRules)
        (location, notes) = (event.location, event.notes)
    }
}

struct EventRef: Decodable { let id: String; var occurrence: Date? }

struct EventChange: Decodable {
    var id: String?
    var occurrence, start, end: Date?
    var title, calendar, location, notes: String?
    var allDay: Bool?
}

struct EventQuery: Decodable {
    let start, end: Date
    var calendar, search: String?

    func check() throws {
        guard end > start else { throw failed("end must be after start") }
        // EventKit quietly returns only the first four years of a longer range.
        guard end.timeIntervalSince(start) <= 366 * 24 * 3600 else { throw failed("ask for at most a year at a time") }
    }
}

extension CalendarCapability {
    static let definitions = """
    [
      {"name":"list_calendars","title":"List calendars","description":"The calendars on this device, with their account and whether events can be added.",
       "inputSchema":{"type":"object","properties":{}},"annotations":{"readOnlyHint":true}},
      {"name":"list_events","title":"List events","description":"Events between two times, at most a year apart, soonest first. Times are ISO 8601 with an offset.",
       "inputSchema":{"type":"object","required":["start","end"],"properties":{
         "start":{"type":"string","format":"date-time"},"end":{"type":"string","format":"date-time"},
         "calendar":{"type":"string","description":"Only this calendar, by name."},
         "search":{"type":"string","description":"Only events with this in the title, place or notes."}}},
       "annotations":{"readOnlyHint":true}},
      {"name":"create_event","title":"Create an event","description":"Adds an event, to the default calendar unless one is named.",
       "inputSchema":{"type":"object","required":["title","start","end"],"properties":{
         "title":{"type":"string"},"start":{"type":"string","format":"date-time"},"end":{"type":"string","format":"date-time"},
         "all_day":{"type":"boolean"},"calendar":{"type":"string"},"location":{"type":"string"},"notes":{"type":"string"}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":false}},
      {"name":"update_event","title":"Change an event","description":"Changes what is given and keeps the rest. Moving the start keeps the length unless end is given. Of a repeating event, changes the one occurrence.",
       "inputSchema":{"type":"object","required":["id"],"properties":{
         "id":{"type":"string"},"occurrence":{"type":"string","format":"date-time","description":"Of a repeating event, when the occurrence starts now."},
         "title":{"type":"string"},"start":{"type":"string","format":"date-time"},"end":{"type":"string","format":"date-time"},
         "all_day":{"type":"boolean"},"calendar":{"type":"string"},"location":{"type":"string"},"notes":{"type":"string"}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":true}},
      {"name":"delete_event","title":"Delete an event","description":"Deletes an event; of a repeating one, the one occurrence.",
       "inputSchema":{"type":"object","required":["id"],"properties":{
         "id":{"type":"string"},"occurrence":{"type":"string","format":"date-time"}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":true}}
    ]
    """
}
