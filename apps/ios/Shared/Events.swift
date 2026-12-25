import Foundation

// What the Mac's calendar and reminders are used for here, in words for this phone's notification and activity.

private struct Titled: Decodable { let title: String? }

/// An event or a reminder by its title, cut to fit a notification.
private func named(_ arguments: String, or something: String) -> String {
    guard let title = (try? Wire.decoder.decode(Titled.self, from: Data(arguments.utf8)))?.title, !title.isEmpty else { return something }
    return "“\(title.count > 60 ? title.prefix(59) + "…" : title)”"
}

extension CalendarCapability {
    func about(tool: String, arguments: String) throws -> String? {
        switch tool {
        case "create_event": "\(named(arguments, or: "an event")) to your calendar"
        case "update_event": "\(named(arguments, or: "an event")) in your calendar"
        case "delete_event": "an event from your calendar"
        default: "your calendar"
        }
    }
}

extension RemindersCapability {
    func about(tool: String, arguments: String) throws -> String? {
        switch tool {
        case "create_reminder": "\(named(arguments, or: "a reminder")) to your reminders"
        case "update_reminder": "\(named(arguments, or: "a reminder")) in your reminders"
        case "delete_reminder": "a reminder"
        default: "your reminders"
        }
    }
}
