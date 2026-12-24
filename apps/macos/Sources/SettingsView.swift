import SwiftUI

/// Whose this Mac is to Tower, what it is called, and which Tower. The name and the Tower are used only once applied, so a half-typed address is
/// never dialed.
struct SettingsView: View {
    let device: Device
    @State private var name = ""
    @State private var ownTower = false
    @State private var tower = ""
    @State private var login = OpensAtLogin()
    @State private var problem: String?

    /// What would be applied: no address is the account's.
    private var address: String { ownTower ? tower.trimmingCharacters(in: .whitespaces) : "" }
    private var changed: Bool { address != device.ownTower || name != device.name }
    private var usable: Bool { Device.usable(name: name) && (!ownTower || Device.usable(tower: address)) }

    var body: some View {
        Form {
            if device.account != nil || device.status == .signedOut {
                Section("Account") {
                    if let account = device.account {
                        LabeledContent {
                            Button("Sign Out") { attempt { try await device.signOut() } }
                        } label: {
                            Text(account)
                            Text("Agents can’t reach this Mac while you’re signed out.")
                        }
                    } else {
                        LabeledContent("You’re signed out") { SignInButton() }
                    }
                }
            }
            Section("This Mac") {
                TextField("Name", text: $name, prompt: Text(Device.suggestedName))
                if !Device.usable(name: name) { Text(Device.nameRule).font(.callout).foregroundStyle(.orange) }
                Toggle("Open at login", isOn: $login.isOn)
                if let problem = login.problem { Text(problem).font(.callout).foregroundStyle(.red) }
            }
            Section {
                if Device.hub != nil {
                    Picker("Connect to", selection: $ownTower) {
                        Text("Your account").tag(false)
                        Text("My own Tower").tag(true)
                    }
                }
                if ownTower { TextField("Address", text: $tower, prompt: Text("http://tower:8100")) }
                if device.status == .notTheTower {
                    LabeledContent {
                        Button("Trust This Tower") { attempt { try await device.trustTower() } }
                    } label: {
                        Text("Another Tower answers here")
                        Text("Trust it only if you set your Tower up anew. It could be someone else’s.")
                    }
                }
            } header: {
                Text("Tower")
            } footer: {
                if let problem {
                    Text(problem).foregroundStyle(.red)
                } else if ownTower {
                    Text("This Mac must be able to reach this address.")
                }
            }
        }
        .formStyle(.grouped)
        .safeAreaInset(edge: .bottom) {
            HStack {
                Spacer()
                Button("Apply") {
                    device.ownTower = address
                    device.name = name
                    device.start()
                }
                .buttonStyle(.glassProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(!usable || !changed)
            }
            .padding(16)
        }
        .frame(width: 460)
        .fixedSize(horizontal: false, vertical: true)
        .onAppear { (name, tower, ownTower) = (device.name, device.ownTower, Device.hub == nil || !device.ownTower.isEmpty) }
    }

    private func attempt(_ work: @escaping () async throws -> Void) {
        problem = nil
        Task { do { try await work() } catch { problem = error.localizedDescription } }
    }
}
