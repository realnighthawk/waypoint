import ServiceManagement
import SwiftUI

/// Where Tower is and what this Mac is called. Edited here, and used only once applied, so a half-typed address is never dialed.
struct SettingsView: View {
    let device: Device
    @State private var tower = ""
    @State private var name = ""
    @State private var opensAtLogin = SMAppService.mainApp.status == .enabled
    @State private var problem: String?

    private var changed: Bool { tower != device.towerURL || name != device.name }
    private var usable: Bool { Device.usable(tower: tower, name: name) }

    var body: some View {
        Form {
            Section {
                TextField("Tower address", text: $tower, prompt: Text("http://tower:8100"))
                TextField("Name of this Mac", text: $name, prompt: Text("macbook"))
            } footer: {
                Text(name.isEmpty || Device.usable(name: name)
                    ? "This Mac must be able to reach this address."
                    : "A name is lowercase letters, digits and hyphens.")
            }
            if device.status == .notTheTower {
                Section {
                    LabeledContent("Another Tower answers here") {
                        Button("Trust This Tower") {
                            Task { do { try await device.trustTower() } catch { problem = error.localizedDescription } }
                        }
                    }
                } footer: {
                    Text("Only if you set your Tower up anew. It could be someone else’s.")
                }
            }
            Section {
                Toggle("Open at login", isOn: $opensAtLogin)
            } footer: {
                if let problem { Text(problem).foregroundStyle(.red) }
            }
        }
        .formStyle(.grouped)
        .safeAreaInset(edge: .bottom) {
            HStack {
                Spacer()
                Button(device.running ? "Reconnect" : "Connect", action: apply)
                    .buttonStyle(.glassProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(!usable || (!changed && device.status == .linked))
            }
            .padding(16)
        }
        .frame(width: 440)
        .fixedSize(horizontal: false, vertical: true)
        .onAppear { (tower, name) = (device.towerURL, device.name) }
        .onChange(of: opensAtLogin) { _, on in
            guard on != (SMAppService.mainApp.status == .enabled) else { return }
            do {
                try on ? SMAppService.mainApp.register() : SMAppService.mainApp.unregister()
                problem = nil
            } catch {
                (opensAtLogin, problem) = (!on, error.localizedDescription)
            }
        }
    }

    private func apply() {
        (device.towerURL, device.name) = (tower.trimmingCharacters(in: .whitespaces), name)
        device.start()
    }
}
