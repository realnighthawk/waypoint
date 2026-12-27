import SwiftUI

/// What the menu bar item opens: how this Mac stands with Tower, and what agents may use on it. Glass is on the controls only; the panel is
/// already the system's glass, and content on it stays plain.
struct Panel: View {
    let device: Device
    @Environment(\.openSettings) private var openSettings
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            StatusHeader(status: device.shown, name: device.inUse.first?.sentence ?? device.name)
            if device.status == .signedOut {
                SignInButton().controlSize(.large)
                if let code = device.waitingCode { Text("Or add it in the Hub with the code **\(code)**.").font(.callout).foregroundStyle(.secondary) }
            } else {
                CapabilityList(device: device)
            }
            if let ask = device.asking {
                AskingRow(ask: ask, accept: { await device.acceptFollowing() }, decline: { await device.stopFollowing() })
            }
            if let now = device.following { FollowingRow(now: now) { await device.stopFollowing() } }
            if let now = device.progressing { ProgressRow(now: now) { await device.stopFollowing() } }
            controls
        }
        .padding(16)
        .frame(width: 320)
        .onAppear {
            device.refreshPermissions()
            device.dial()
        }
        .task { await device.refreshFollowing() }
    }

    private var controls: some View {
        GlassEffectContainer(spacing: 8) {
            HStack(spacing: 8) {
                if device.running, device.status != .linked, device.status != .signedOut {
                    Button("Try now", systemImage: "arrow.clockwise") { device.dial() }
                        .labelStyle(.iconOnly)
                        .help("Try Tower again now")
                }
                StopButton(device: device).labelStyle(.iconOnly)
                Button("Open Waypoint") {
                    openWindow(id: "main")
                    NSApplication.shared.activate()
                }
                Spacer()
                Button("Settings…", systemImage: "gearshape") {
                    openSettings()
                    NSApplication.shared.activate() // it has no Dock icon, so its window would open behind the others
                }
                .labelStyle(.iconOnly)
                .help("Settings")
                .keyboardShortcut(",")
                Button("Quit Waypoint", systemImage: "power") { NSApplication.shared.terminate(nil) }
                    .labelStyle(.iconOnly)
                    .help("Quit Waypoint")
                    .keyboardShortcut("q")
            }
            .buttonStyle(.glass)
        }
    }
}

/// What agents may use on this Mac, each with its permission.
struct CapabilityList: View {
    let device: Device
    /// Says what each is for, where there is room.
    var explained = false

    var body: some View {
        VStack(spacing: 0) {
            ForEach(device.capabilities, id: \.name) { capability in
                if capability.name != device.capabilities.first?.name { Divider().padding(.leading, 48) }
                CapabilityRow(title: capability.title, summary: explained ? capability.summary : nil, symbol: capability.symbol, allowed: device.allowed.contains(capability.name)) { await device.allow(capability) }
                    .contextMenu {
                        if let ours = capability as? any Forbiddable, device.allowed.contains(ours.name) { Button("Don’t Allow") { device.forbid(ours) } }
                    }
            }
        }
        .background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 12))
    }
}

/// An agent's ask to follow something or report progress on this Mac. Nothing happens until the person accepts it here (ADR 0006).
struct AskingRow: View {
    let ask: Asking
    let accept: () async -> Void
    let decline: () async -> Void

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "hand.raised.fill").foregroundStyle(.orange).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text("\(ask.agent.map { "\(Agent.name(of: $0)) wants" } ?? "An agent wants") to \(ask.isProgress ? "report progress" : "follow \(ask.said)")")
                    .fixedSize(horizontal: false, vertical: true)
                Text("For up to \(ask.seconds / 60 > 0 ? "\(ask.seconds / 60) min" : "\(ask.seconds) s")").font(.callout).foregroundStyle(.secondary)
            }
            Spacer()
            Button("Decline") { Task { await decline() } }.buttonStyle(.glass).controlSize(.small)
            Button("Accept") { Task { await accept() } }.buttonStyle(.glass).controlSize(.small)
        }
        .padding(12)
        .background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 12))
        .accessibilityElement(children: .contain)
    }
}

/// What an agent is following on this Mac now, and the person's end to it (ADR 0006).
struct FollowingRow: View {
    let now: Following
    let stop: () async -> Void

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "eye.fill").foregroundStyle(.green).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text("Following \(now.said)").fixedSize(horizontal: false, vertical: true)
                Text("For up to \(now.seconds / 60 > 0 ? "\(now.seconds / 60) min" : "\(now.seconds) s")").font(.callout).foregroundStyle(.secondary)
            }
            Spacer()
            Button("Stop") { Task { await stop() } }.buttonStyle(.glass).controlSize(.small)
        }
        .padding(12)
        .background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 12))
        .accessibilityElement(children: .contain)
    }
}

/// The progress an agent is reporting on this Mac now — its latest step — and the person's end to it (ADR 0006).
struct ProgressRow: View {
    let now: Progress
    let stop: () async -> Void

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "text.bubble.fill").foregroundStyle(.green).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(now.text.map { "Reporting: \($0)" } ?? "Reporting progress…").fixedSize(horizontal: false, vertical: true)
                Text("For up to \(now.seconds / 60 > 0 ? "\(now.seconds / 60) min" : "\(now.seconds) s")").font(.callout).foregroundStyle(.secondary)
            }
            Spacer()
            Button("Stop") { Task { await stop() } }.buttonStyle(.glass).controlSize(.small)
        }
        .padding(12)
        .background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 12))
        .accessibilityElement(children: .contain)
    }
}

/// Ends what agents are doing on this Mac and refuses more, until the person resumes.
struct StopButton: View {
    let device: Device

    var body: some View {
        Button(device.stopped ? "Resume" : "Stop", systemImage: device.stopped ? "play.fill" : "stop.fill") { device.stopped.toggle() }
            .contentTransition(.symbolEffect(.replace))
            .help(device.stopped ? "Let agents use this Mac again" : "Stop everything agents are doing on this Mac")
            .disabled(!device.running)
    }
}

struct StatusHeader: View {
    let status: Device.Status
    let name: String

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: status.symbol)
                .font(.title2)
                .foregroundStyle(status.tint)
                .symbolEffect(.pulse, isActive: status == .connecting)
                .contentTransition(.symbolEffect(.replace))
                .frame(width: 28)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(status.title).font(.headline)
                Text(status.detail ?? name)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .animation(.default, value: status)
        .accessibilityElement(children: .combine)
    }
}

struct CapabilityRow: View {
    let title: String
    var summary: String?
    let symbol: String
    let allowed: Bool
    let allow: () async -> Void

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: symbol).frame(width: 20).foregroundStyle(.secondary).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(title)
                if let summary { Text(summary).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            }
            Spacer()
            if allowed {
                Label("Allowed", systemImage: "checkmark").font(.callout).foregroundStyle(.secondary)
            } else {
                Button("Allow…") { Task { await allow() } }.buttonStyle(.glass).controlSize(.small).accessibilityLabel("Allow \(title)")
            }
        }
        .frame(minHeight: 24)
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .accessibilityElement(children: .contain)
    }
}

#Preview("Linked") { StatusHeader(status: .linked, name: "macbook").padding() }
#Preview("Refused") { StatusHeader(status: .down("Tower refused the link: this Mac is another device"), name: "macbook").frame(width: 288).padding() }
