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
            VStack(spacing: 0) {
                ForEach(device.capabilities, id: \.name) { capability in
                    if capability.name != device.capabilities.first?.name { Divider().padding(.leading, 48) }
                    CapabilityRow(title: capability.title, symbol: capability.symbol, allowed: device.allowed.contains(capability.name)) { await device.allow(capability) }
                        .contextMenu {
                            if let ours = capability as? any Forbiddable, device.allowed.contains(ours.name) { Button("Don’t Allow") { device.forbid(ours) } }
                        }
                }
            }
            .background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 12))
            controls
        }
        .padding(16)
        .frame(width: 320)
        .onAppear {
            device.refreshPermissions()
            device.dial()
        }
    }

    private var controls: some View {
        GlassEffectContainer(spacing: 8) {
            HStack(spacing: 8) {
                if device.running, device.status != .linked {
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
    let symbol: String
    let allowed: Bool
    let allow: () async -> Void

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: symbol).frame(width: 20).foregroundStyle(.secondary).accessibilityHidden(true)
            Text(title)
            Spacer()
            if allowed {
                Label("Allowed", systemImage: "checkmark").font(.callout).foregroundStyle(.secondary)
            } else {
                Button("Allow…") { Task { await allow() } }.buttonStyle(.glassProminent).controlSize(.small)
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
