import SwiftUI

/// One switch, and under it what agents may use and what they did.
struct Home: View {
    let phone: Phone
    @State private var showsAccount = false

    var body: some View {
        NavigationStack {
            List {
                Section {
                    PowerSwitch(phone: phone)
                        .frame(maxWidth: .infinity)
                        .listRowBackground(Color.clear)
                        .listRowInsets(EdgeInsets())
                }
                // Each its own, with its own answer and its own Stop (ADR 0011).
                if !phone.sessions.asks.isEmpty {
                    Section("Asking") { ForEach(phone.sessions.asks, id: \.id) { AskRow(ask: $0, phone: phone) } }
                }
                if !phone.sessions.running.isEmpty {
                    Section("Now") { ForEach(phone.sessions.running, id: \.id) { SessionRow(now: $0, phone: phone) } }
                }
                if !phone.waiting.isEmpty {
                    Section("Waiting for you") {
                        ForEach(phone.waiting) { handoff in
                            Button { Task { await phone.start(handoff.id) } } label: {
                                Label {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(handoff.title).foregroundStyle(.primary)
                                        Text("\(handoff.detail)\n\(handoff.by), \(handoff.at.formatted(.relative(presentation: .named)))").font(.footnote).foregroundStyle(.secondary)
                                    }
                                } icon: { Image(systemName: handoff.symbol) }
                            }
                            .swipeActions { Button("Dismiss", role: .destructive) { phone.dismiss(handoff.id) } }
                        }
                    }
                }
                if !phone.alarms.isEmpty {
                    Section {
                        ForEach(phone.alarms) { alarm in
                            LabeledContent {
                                Button("Cancel", role: .destructive) { phone.cancel(alarm) }.buttonStyle(.borderless).accessibilityLabel("Cancel \(alarm.label)")
                            } label: {
                                Text(alarm.when)
                                Text(alarm.label)
                            }
                        }
                    } header: { Text("Waypoint alarms") } footer: { Text("Set by your agents. They ring like any alarm, but aren’t in Clock.") }
                }
                Section("Agents can use") {
                    ForEach(phone.capabilities, id: \.name) { CapabilityRow(phone: phone, capability: $0) }
                }
                Section("Activity") {
                    ForEach(phone.records.calls.prefix(4)) { CallRow(call: $0) }
                    if phone.records.calls.isEmpty {
                        Text("Nothing yet. Every use is listed here.").foregroundStyle(.secondary)
                    } else {
                        NavigationLink("See all") { Activity(records: phone.records) }
                    }
                }
            }
            .navigationTitle("Waypoint")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                Button("Account", systemImage: "person.crop.circle") { showsAccount = true }
            }
            .sheet(isPresented: $showsAccount) { Account(phone: phone) }
            .sheet(isPresented: Binding { phone.shown != nil } set: { if !$0 { phone.shown = nil } }) { if let shown = phone.shown { Shown(shown: shown) } }
            .refreshable { await phone.records.refresh() }
        }
    }
}

/// The whole phone's switch, as a VPN app has one.
private struct PowerSwitch: View {
    let phone: Phone
    @ScaledMetric(relativeTo: .largeTitle) private var size = 148.0
    @State private var turning = false

    var body: some View {
        let standing = phone.standing
        VStack(spacing: 24) {
            Button {
                turning = true
                Task { await phone.turn(on: !phone.isOn); turning = false }
            } label: {
                Image(systemName: "power")
                    .font(.system(size: size * 0.34, weight: .medium))
                    .foregroundStyle(phone.isOn ? Color.onAmber : .secondary)
                    .frame(width: size, height: size)
                    .contentShape(.circle)
            }
            .buttonStyle(.plain)
            .glassEffect(phone.isOn ? .regular.tint(.amber).interactive() : .regular.interactive(), in: .circle)
            .symbolEffect(.pulse, isActive: phone.isOn && !phone.isReady)
            .disabled(turning)
            .sensoryFeedback(.impact, trigger: phone.isOn)
            .accessibilityRepresentation {
                Toggle("Agents can reach this phone", isOn: Binding { phone.isOn } set: { on in Task { await phone.turn(on: on) } })
            }
            VStack(spacing: 8) {
                Text(standing.title).font(.title.weight(.semibold)).contentTransition(.opacity)
                Text(standing.detail).font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true)
                if phone.isOn, phone.canNotify == false { Button("Allow Notifications") { phone.openSettings() }.buttonStyle(.glass) }
            }
            .padding(.horizontal, 24)
            .accessibilityElement(children: .contain)
        }
        .padding(.vertical, 32)
        .animation(.smooth, value: phone.isOn)
        .animation(.smooth, value: standing.title)
    }
}

/// An agent's ask to follow or report here, waiting for the person (ADR 0006 decision 2): who asks, what for, how long.
private struct AskRow: View {
    let ask: SessionSign
    let phone: Phone

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    Text(ask.headline)
                    Text("For up to \(Duration.seconds(ask.seconds).formatted(.units(allowed: [.hours, .minutes, .seconds], width: .wide)))")
                        .font(.footnote).foregroundStyle(.secondary)
                }
            } icon: { Image(systemName: ask.mode == .progress ? "text.bubble" : ask.connection == "location" ? "location" : "eye") }
            HStack {
                Button("Accept") { Task { await phone.acceptSession(ask) } }.buttonStyle(.borderedProminent).tint(.amber)
                Button("Decline", role: .destructive) { Task { await phone.stopSession(ask.id) } }
            }
        }
        .padding(.vertical, 4)
    }
}

/// A session running on this phone, followed or reporting progress: its latest step, its time, and the person's stop (ADR 0011).
private struct SessionRow: View {
    let now: SessionSign
    let phone: Phone

    var body: some View {
        HStack {
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    Text(now.headline)
                    if let step = now.step { Text(step) }
                    if let end = now.endsAt { Text("Ends \(end, style: .relative)").font(.footnote).foregroundStyle(.secondary) }
                }
            } icon: { Image(systemName: now.mode == .progress ? "text.bubble" : "eye").foregroundStyle(.green) }
            Spacer()
            Button("Stop", role: .destructive) { Task { await phone.stopSession(now.id) } }.buttonStyle(.borderless)
        }
    }
}

private struct CapabilityRow: View {
    let phone: Phone
    let capability: any Permitted

    var body: some View {
        HStack {
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    Text(capability.title)
                    Text(capability.summary).font(.footnote).foregroundStyle(.secondary)
                }
            } icon: { Image(systemName: capability.symbol).foregroundStyle(.primary) }
            Spacer()
            if phone.allowed.contains(capability.name) {
                if let connection = phone.records.connections.first(where: { $0.name == capability.name }) {
                    Toggle(capability.title, isOn: Binding { connection.enabled } set: { on in Task { await phone.records.set(connection, on: on) } }).labelsHidden()
                }
            } else {
                Button("Allow…") { Task { await phone.allow(capability) } }.buttonStyle(.glass).accessibilityLabel("Allow \(capability.title)")
            }
        }
    }
}

struct CallRow: View {
    let call: CallRecord

    var body: some View {
        Label {
            VStack(alignment: .leading, spacing: 2) {
                Text(call.sentence)
                Text(call.at, format: .relative(presentation: .named)).font(.footnote).foregroundStyle(.secondary)
                if !call.why.isEmpty { Text(call.why).font(.footnote).foregroundStyle(.secondary) }
            }
        } icon: {
            switch call.outcome {
            case .ran: Image(systemName: "checkmark").foregroundStyle(.secondary)
            case .failed: Image(systemName: "exclamationmark.triangle").foregroundStyle(.orange)
            case .denied: Image(systemName: "nosign").foregroundStyle(.red)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

private struct Activity: View {
    let records: Records

    var body: some View {
        List {
            ForEach(records.calls) { CallRow(call: $0) }
            if records.moreCalls { Button("Show Older") { Task { await records.readOlder() } } }
        }
        .navigationTitle("Activity")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await records.refresh() }
    }
}

private struct Account: View {
    let phone: Phone
    @Environment(\.dismiss) private var dismiss
    @State private var problem: String?

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Text(phone.name).textSelection(.enabled)
                } header: { Text("Name of this phone") } footer: { Text("Your agents see it by this phone’s name, in Settings > General > About.") }
                Section("Account") {
                    if let account = phone.account { Text(account) }
                    Button("Sign Out", role: .destructive) {
                        Task { do { try await phone.signOut(); dismiss() } catch { problem = error.localizedDescription } }
                    }
                }
                if let problem { Text(problem).foregroundStyle(.red) }
            }
            .navigationTitle("This Phone")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done", systemImage: "checkmark") { dismiss() }
                }
            }
        }
        .presentationDetents([.medium, .large])
    }
}

extension Color {
    /// The landing page's: Waypoint is on.
    static let amber = Color(red: 0.925, green: 0.725, blue: 0.314)
    static let onAmber = Color(red: 0.106, green: 0.082, blue: 0.016)
}

/// What an agent shows the person through the interface: words or an image, until they close it (ADR 0012).
private struct Shown: View {
    let shown: Showing
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            ScrollView {
                switch shown {
                case .words(let words): Text(words).font(.title3).frame(maxWidth: .infinity, alignment: .leading).padding()
                case .image(let data, _):
                    if let image = UIImage(data: data) { Image(uiImage: image).resizable().scaledToFit().padding() } else { Text("This image can't be shown.").padding() }
                }
            }
            .navigationTitle("Shown by an agent")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }
}
