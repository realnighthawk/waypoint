import SwiftUI

/// The app's window: what has happened on this Mac, what it offers, and who has called it. The sidebar and toolbar are the system's glass; what
/// they frame stays plain.
struct MainWindow: View {
    let device: Device
    @State private var records: Records
    @AppStorage("section") private var section = Section.activity

    enum Section: String, CaseIterable, Identifiable {
        case activity = "Activity", connections = "Connections", agents = "Agents"
        var id: Self { self }
        var symbol: String {
            switch self {
            case .activity: "list.bullet.rectangle"
            case .connections: "puzzlepiece.extension"
            case .agents: "sparkles"
            }
        }
    }

    init(device: Device) {
        self.device = device
        _records = State(initialValue: Records(device: device))
    }

    var body: some View {
        NavigationSplitView {
            List(Section.allCases, selection: Binding { section } set: { section = $0 ?? section }) { Label($0.rawValue, systemImage: $0.symbol) }
                .navigationSplitViewColumnWidth(min: 180, ideal: 200)
                .safeAreaInset(edge: .bottom) {
                    StatusHeader(status: device.shown, name: device.inUse.first?.sentence ?? device.name)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(16)
                }
        } detail: {
            Group {
                switch section {
                case .activity: ActivityView(records: records)
                case .connections: ConnectionsView(records: records, device: device)
                case .agents: AgentsView(records: records, inUse: device.inUse)
                }
            }
            .navigationTitle(section.rawValue)
            .toolbar {
                ToolbarItem(placement: .primaryAction) { StopButton(device: device).labelStyle(.titleAndIcon).keyboardShortcut(".") }
            }
            .safeAreaInset(edge: .bottom) {
                if let problem = records.problem {
                    Label(problem, systemImage: "exclamationmark.triangle").font(.callout).padding(12).glassEffect(in: .capsule).padding(12)
                }
            }
        }
        .frame(minWidth: 720, minHeight: 420)
        .onChange(of: device.inUse) { Task { await records.refresh() } }
        // Read again while the window is open, for what changes without a call.
        .task(id: device.running) {
            while !Task.isCancelled, device.running {
                await records.refresh()
                try? await Task.sleep(for: .seconds(2))
            }
        }
        // In the Dock, with a menu bar of its own, while it is open.
        .onAppear { NSApplication.shared.setActivationPolicy(.regular) }
        .onDisappear { NSApplication.shared.setActivationPolicy(.accessory) }
    }
}

struct ActivityView: View {
    let records: Records
    @State private var search = ""
    @State private var outcome: Call.Outcome?

    private var shown: [Call] {
        records.calls.filter { call in
            (outcome == nil || call.outcome == outcome)
                && (search.isEmpty || [call.by, call.connection, call.tool, call.detail ?? "", call.why].contains { $0.localizedCaseInsensitiveContains(search) })
        }
    }

    var body: some View {
        Table(shown) {
            TableColumn("When") { call in
                Text(call.at, format: .dateTime.month().day().hour().minute().second()).monospacedDigit().foregroundStyle(.secondary)
            }
            .width(min: 120, ideal: 140)
            TableColumn("Agent", value: \.by).width(min: 90, ideal: 130)
            TableColumn("Connection", value: \.connection).width(min: 90, ideal: 110)
            TableColumn("Tool") { call in
                Text("\(call.tool)  \(Text(call.detail ?? "").foregroundStyle(.secondary))").help(call.detail ?? "")
            }
            TableColumn("Result") { OutcomeLabel(outcome: $0.outcome) }.width(min: 80, ideal: 90)
            TableColumn("Why") { Text($0.why).foregroundStyle(.secondary).help($0.why).textSelection(.enabled) }
        }
        .overlay {
            if records.calls.isEmpty {
                ContentUnavailableView("No calls yet", systemImage: "list.bullet.rectangle", description: Text("Every tool an agent uses on this Mac is listed here."))
            } else if shown.isEmpty {
                ContentUnavailableView.search
            }
        }
        .searchable(text: $search, prompt: "Search")
        .toolbar {
            Picker("Result", selection: $outcome) {
                Text("All").tag(Call.Outcome?.none)
                ForEach(Call.Outcome.allCases, id: \.self) { Text($0.rawValue).tag(Optional($0)) }
            }
            .pickerStyle(.segmented)
        }
        .safeAreaInset(edge: .bottom) {
            if records.moreCalls {
                Button("Show Older") { Task { await records.readOlder() } }.buttonStyle(.glass).padding(12)
            }
        }
    }
}

struct OutcomeLabel: View {
    let outcome: Call.Outcome
    var body: some View {
        switch outcome {
        case .ran: Label("Ran", systemImage: "checkmark").foregroundStyle(.secondary)
        case .failed: Label("Failed", systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
        case .denied: Label("Denied", systemImage: "nosign").foregroundStyle(.red)
        }
    }
}

struct ConnectionsView: View {
    let records: Records
    let device: Device
    @State private var open: Set<String> = []

    var body: some View {
        Form {
            ForEach(records.connections) { connection in
                let tools = records.tools.filter { $0.connection == connection.name }
                let row = ConnectionRow(connection: connection, tools: tools, waiting: waiting(connection), isOpen: open.contains(connection.name)) {
                    withAnimation(.snappy) { if open.remove(connection.name) == nil { open.insert(connection.name) } }
                } set: { on in
                    Task { await set(connection, on: on) }
                }
                SwiftUI.Section {
                    row
                    if row.showsTools {
                        if connection.name == InterfaceCapability.connection { InterfaceApps(device: device).padding(.leading, 40).disabled(!row.isOn) }
                        ForEach(tools) { tool in
                            Toggle(isOn: Binding { tool.enabled } set: { on in Task { await records.set(tool, on: on) } }) {
                                Text(tool.title ?? tool.tool)
                                Text(tool.annotations?.readOnlyHint == true ? "Only reads" : "Can change things")
                            }
                            .controlSize(.mini)
                            .padding(.leading, 40)
                            .disabled(!row.isOn)
                            .help(tool.description ?? "")
                        }
                    }
                }
            }
        }
        .formStyle(.grouped)
        .onAppear { device.refreshPermissions() }
        // Back from System Settings, where some are allowed.
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in device.refreshPermissions() }
        .overlay {
            if records.connections.isEmpty {
                ContentUnavailableView("Nothing connected", systemImage: "puzzlepiece.extension", description: Text("Connect this Mac’s capabilities in the Hub."))
            }
        }
    }

    /// The capability behind a connection, if the person has yet to allow it.
    private func waiting(_ connection: Connection) -> (any OnDevice)? {
        device.capabilities.first { $0.name == connection.name && !device.allowed.contains($0.name) }
    }

    /// Turning one on is also how the person allows it.
    private func set(_ connection: Connection, on: Bool) async {
        if on, let capability = waiting(connection) { await device.allow(capability) }
        if on != connection.enabled { await records.set(connection, on: on) } else { await records.refresh() }
    }
}

/// The apps Interface may use: none until the person adds them.
struct InterfaceApps: View {
    let device: Device
    @State private var adding = false
    @State private var refused = false

    var body: some View {
        ForEach(device.interfaceApps, id: \.self) { id in
            let app = NSWorkspace.shared.urlForApplication(withBundleIdentifier: id)
            HStack(spacing: 8) {
                if let app { Image(nsImage: NSWorkspace.shared.icon(forFile: app.path)).resizable().frame(width: 20, height: 20).accessibilityHidden(true) }
                Text(app.map(InterfaceCapability.name(of:)) ?? id)
                Spacer()
                Button("Remove", systemImage: "minus.circle") { device.interfaceApps.removeAll { $0 == id } }.labelStyle(.iconOnly).buttonStyle(.borderless)
            }
        }
        HStack {
            Text(device.interfaceApps.isEmpty ? "Add the apps agents may use" : "").foregroundStyle(.secondary)
            Spacer()
            Button("Add App…") { adding = true }
        }
        .fileImporter(isPresented: $adding, allowedContentTypes: [.applicationBundle], allowsMultipleSelection: true) { chosen in
            let ids = ((try? chosen.get()) ?? []).compactMap { Bundle(url: $0)?.bundleIdentifier }
            refused = ids.contains(where: InterfaceCapability.never.contains)
            device.interfaceApps += ids.filter { !InterfaceCapability.never.contains($0) && !device.interfaceApps.contains($0) }
        }
        .fileDialogDefaultDirectory(URL(filePath: "/Applications"))
        .alert("Agents can’t use password apps or Waypoint itself", isPresented: $refused) {}
    }
}

/// One connection: what it is, how many of its tools are on, and its switch. The rest of the row opens its tools.
struct ConnectionRow: View {
    let connection: Connection
    let tools: [Tool]
    let waiting: (any OnDevice)?
    let isOpen: Bool
    let toggleOpen: () -> Void
    let set: @MainActor (Bool) -> Void

    var isOn: Bool { connection.enabled && waiting == nil }
    var showsTools: Bool { isOpen && canOpen }
    private var canOpen: Bool { !tools.isEmpty && waiting == nil }

    var body: some View {
        HStack(spacing: 12) {
            Button(action: toggleOpen) {
                HStack(spacing: 12) {
                    Image(systemName: "chevron.right")
                        .font(.caption.bold())
                        .foregroundStyle(.tertiary)
                        .rotationEffect(.degrees(showsTools ? 90 : 0))
                        .opacity(canOpen ? 1 : 0)
                        .frame(width: 12)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(connection.displayName).font(.headline)
                        Text(detail).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 12)
                }
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .disabled(!canOpen)
            .accessibilityLabel("\(connection.displayName), \(detail)")
            .accessibilityHint(canOpen ? (isOpen ? "Hides its tools" : "Shows its tools") : "")
            Toggle(connection.displayName, isOn: Binding { isOn } set: { on in set(on) }).labelsHidden()
        }
        .padding(.vertical, 4)
    }

    private var detail: String {
        if waiting != nil { return "Turn on to allow it on this Mac" }
        if !connection.enabled { return "Off" }
        switch connection.status {
        case "available":
            let on = tools.count(where: \.enabled)
            return on == tools.count ? "\(on) tools" : "\(on) of \(tools.count) tools on"
        case "connecting": return "Connecting"
        default: return connection.lastError ?? "Unavailable"
        }
    }
}

struct AgentsView: View {
    let records: Records
    let inUse: [InUse]

    var body: some View {
        List(records.agents) { agent in
            let now = inUse.first { $0.agent == agent.id }
            HStack(spacing: 12) {
                Image(systemName: now == nil ? "sparkles" : "bolt.horizontal.circle.fill").font(.title2).foregroundStyle(now == nil ? Color.secondary : .green).frame(width: 28).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text(agent.name).font(.headline)
                    Text(now.map { "Using \($0.detail ?? "\($0.connection), \($0.tool)")" } ?? agent.connections.formatted()).foregroundStyle(.secondary)
                }
                Spacer()
                if now != nil { Text("Now").foregroundStyle(.secondary) } else if let last = agent.lastCall { Text(last, format: .relative(presentation: .named)).foregroundStyle(.secondary) }
            }
            .padding(.vertical, 8)
            .help(agent.id)
            .accessibilityElement(children: .combine)
        }
        .overlay {
            if records.agents.isEmpty {
                ContentUnavailableView("No agents yet", systemImage: "sparkles", description: Text("An agent is listed here once it uses something on this Mac."))
            }
        }
    }
}
