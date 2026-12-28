import AppIntents
import SwiftUI
import WidgetKit

@main
struct Widgets: WidgetBundle {
    var body: some Widget {
        SwitchControl()
        StatusWidget()
        SessionSignWidget()
    }
}

/// A session running on this phone, while it runs (ADR 0006 decision 2): who asked, what for, the time left, and Stop.
struct SessionSignWidget: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: SessionActivity.self) { context in
            HStack(spacing: 12) {
                Image(systemName: context.attributes.symbol).font(.title2).foregroundStyle(.yellow)
                VStack(alignment: .leading, spacing: 2) {
                    Text(context.attributes.headline).font(.headline).lineLimit(2)
                    if let step = context.attributes.step(in: context.state) { Text(step).font(.subheadline).lineLimit(2) }
                    Text(timerInterval: Date.now...max(.now, context.attributes.endsAt), countsDown: true).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                }
                Spacer()
                Button(intent: StopSession(session: context.attributes.session)) { Text("Stop") }.tint(.red)
            }
            .padding()
            .activityBackgroundTint(.black.opacity(0.6))
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) { Image(systemName: context.attributes.symbol).foregroundStyle(.yellow) }
                DynamicIslandExpandedRegion(.trailing) {
                    Text(timerInterval: Date.now...max(.now, context.attributes.endsAt), countsDown: true).monospacedDigit().frame(maxWidth: 56)
                }
                DynamicIslandExpandedRegion(.bottom) {
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(context.attributes.headline).font(.callout).lineLimit(1)
                            if let step = context.attributes.step(in: context.state) { Text(step).font(.caption).lineLimit(2) }
                        }
                        Spacer()
                        Button(intent: StopSession(session: context.attributes.session)) { Text("Stop") }.tint(.red)
                    }
                }
            } compactLeading: {
                Image(systemName: context.attributes.symbol).foregroundStyle(.yellow)
            } compactTrailing: {
                Text(timerInterval: Date.now...max(.now, context.attributes.endsAt), countsDown: true).monospacedDigit().frame(maxWidth: 44)
            } minimal: {
                Image(systemName: context.attributes.symbol).foregroundStyle(.yellow)
            }
        }
    }
}

/// The app's switch in Control Center, on the Lock Screen or the Action button.
struct SwitchControl: ControlWidget {
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: Station.control, provider: Provider()) { isOn in
            ControlWidgetToggle("Waypoint", isOn: isOn, action: TurnWaypoint()) { isOn in
                Label(isOn ? "Connected" : "Off", systemImage: isOn ? "door.left.hand.open" : "door.left.hand.closed")
            }
            .tint(.yellow)
        }
        .displayName("Waypoint")
        .description("Let your agents reach this phone, or not.")
    }

    struct Provider: ControlValueProvider {
        let previewValue = true
        func currentValue() async throws -> Bool { Station.isOn }
    }
}

struct TurnWaypoint: SetValueIntent {
    static let title: LocalizedStringResource = "Turn Waypoint On or Off"
    static let description = IntentDescription("Let your agents reach this phone, or not.")
    @Parameter(title: "On") var value: Bool

    /// Tower is told at once, so that on means agents can reach this phone, and off that they no longer see it.
    func perform() async throws -> some IntentResult {
        guard Station.isSignedIn else { throw Problem.signedOut }
        let was = Station.isOn
        Station.isOn = value
        // Off holds without Tower: this phone refuses whatever is still asked.
        if !(await Station.tellTower()), value {
            Station.isOn = was
            throw Problem.unreachable
        }
        Station.redraw()
        return .result()
    }

    enum Problem: Error, CustomLocalizedStringResourceConvertible {
        case signedOut, unreachable
        var localizedStringResource: LocalizedStringResource {
            switch self {
            case .signedOut: "Open Waypoint and sign in first."
            case .unreachable: "Waypoint couldn’t connect. Try again in a moment."
            }
        }
    }
}

/// Whether agents can reach this phone, and the last time one did.
struct StatusWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "org.nighthawklabs.waypoint.status", provider: Provider()) { Status(entry: $0).containerBackground(.fill.tertiary, for: .widget) }
            .configurationDisplayName("Waypoint")
            .description("Whether your agents can reach this phone, and the next alarm they set or the last time one used it.")
            .supportedFamilies([.accessoryCircular, .accessoryRectangular, .accessoryInline])
    }

    struct Entry: TimelineEntry { let date: Date; let isOn: Bool; let last: LastUse?; var alarm: (said: String, at: Date)? }

    struct Provider: TimelineProvider {
        func placeholder(in _: Context) -> Entry { Entry(date: .now, isOn: true, last: nil) }
        func getSnapshot(in _: Context, completion: @escaping (Entry) -> Void) { completion(now) }
        /// Drawn again when something changes (Station.redraw), and once the alarm it shows has rung.
        func getTimeline(in _: Context, completion: @escaping (Timeline<Entry>) -> Void) {
            completion(Timeline(entries: [now], policy: now.alarm.map { .after($0.at.addingTimeInterval(1)) } ?? .never))
        }
        private var now: Entry {
            // A day ahead at most, so that a time alone says when.
            let alarm = AlarmsCapability.next(after: .now).flatMap { $0.at < .now.addingTimeInterval(86_400) ? (said: $0.alarm.label, at: $0.at) : nil }
            return Entry(date: .now, isOn: Station.isOn && Station.isSignedIn, last: Station.lastUse, alarm: alarm)
        }
    }

    struct Status: View {
        let entry: Entry
        @Environment(\.widgetFamily) private var family
        private var symbol: String { entry.isOn ? "door.left.hand.open" : "door.left.hand.closed" }
        private var word: String { entry.isOn ? "Connected" : "Off" }

        var body: some View {
            switch family {
            case .accessoryInline: Label("Waypoint: \(word)", systemImage: symbol)
            case .accessoryCircular:
                ZStack {
                    AccessoryWidgetBackground()
                    VStack(spacing: 2) {
                        Image(systemName: symbol).font(.title3).widgetAccentable()
                        Text(entry.isOn ? "On" : "Off").font(.caption2.weight(.semibold))
                    }
                }
                .accessibilityElement(children: .ignore).accessibilityLabel("Waypoint, \(word)")
            default:
                VStack(alignment: .leading, spacing: 2) {
                    Label(word, systemImage: symbol).font(.headline).widgetAccentable()
                    if let alarm = entry.alarm {
                        Label(alarm.at.formatted(date: .omitted, time: .shortened), systemImage: "alarm").font(.caption)
                        Text(alarm.said).font(.caption).foregroundStyle(.secondary).lineLimit(1).privacySensitive()
                    } else if let last = entry.last {
                        Text(last.said).font(.caption).lineLimit(1).privacySensitive()
                        Text(last.at, style: .relative).font(.caption).foregroundStyle(.secondary)
                    } else {
                        Text(entry.isOn ? "Not used yet" : "Agents can’t reach this phone").font(.caption).foregroundStyle(.secondary)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityElement(children: .combine)
            }
        }
    }
}
