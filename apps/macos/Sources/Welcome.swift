import ServiceManagement
import SwiftUI

/// The first window: sign in, then say what agents may use. Two steps, and the second needs nothing done.
struct Welcome: View {
    let device: Device
    @Environment(\.dismissWindow) private var dismissWindow

    var body: some View {
        VStack(spacing: 0) {
            if device.needsSignIn {
                SignInStep(device: device).transition(.push(from: .leading))
            } else {
                AllowStep(device: device) {
                    device.welcomed = true
                    dismissWindow(id: "welcome")
                }
                .transition(.push(from: .trailing))
            }
        }
        .frame(width: 440)
        .fixedSize(horizontal: false, vertical: true)
        .animation(.smooth, value: device.needsSignIn)
        .inDock()
    }
}

private struct SignInStep: View {
    let device: Device
    @Environment(\.openSettings) private var openSettings
    @Environment(\.webAuthenticationSession) private var browser
    @State private var name = ""
    @State private var signingIn: Task<Void, Never>?
    @State private var problem: String?

    var body: some View {
        VStack(spacing: 24) {
            Image(nsImage: NSApplication.shared.applicationIconImage)
                .resizable()
                .frame(width: 88, height: 88)
                .accessibilityHidden(true)
            VStack(spacing: 8) {
                Text("Let your agents use this Mac").font(.title.weight(.semibold))
                Text("Sign in, then choose what they can use. Nothing is allowed until you allow it.")
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .multilineTextAlignment(.center)
            VStack(alignment: .leading, spacing: 8) {
                Text("Name of this Mac").font(.callout.weight(.medium))
                TextField("Name of this Mac", text: $name, prompt: Text(Device.suggestedName))
                    .textFieldStyle(.roundedBorder)
                    .controlSize(.large)
                    .labelsHidden()
                    .disabled(signingIn != nil)
                Text(Device.usable(name: name) ? "Your agents see it by this name." : Device.nameRule)
                    .font(.callout)
                    .foregroundStyle(Device.usable(name: name) ? Color.secondary : .orange)
            }
            VStack(spacing: 12) {
                Button(action: signIn) {
                    Text("Sign In").foregroundStyle(.white).frame(maxWidth: .infinity)
                }
                .buttonStyle(.glassProminent)
                .controlSize(.extraLarge)
                .keyboardShortcut(.defaultAction)
                .disabled(signingIn != nil || !Device.usable(name: name))
                if signingIn != nil {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text("Continue in your browser").foregroundStyle(.secondary)
                        Button("Cancel", role: .cancel) { signingIn?.cancel() }.buttonStyle(.link)
                    }
                } else if let problem {
                    Label(problem, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.orange)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    Button("I run my own Tower…") {
                        openSettings()
                        NSApplication.shared.activate()
                    }
                    .buttonStyle(.link)
                }
            }
            .font(.callout)
            .frame(minHeight: 72, alignment: .top)
        }
        .padding(.horizontal, 48)
        .padding(.top, 24)
        .padding(.bottom, 24)
        .onAppear { name = device.name }
    }

    private func signIn() {
        problem = nil
        signingIn = Task {
            defer { signingIn = nil }
            device.rename(to: name)
            do { try await device.signIn(in: browser) } catch { problem = error.localizedDescription }
        }
    }
}

private struct AllowStep: View {
    let device: Device
    let done: () -> Void
    @State private var login = OpensAtLogin()

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            VStack(alignment: .leading, spacing: 8) {
                Text("What can agents use?").font(.title.weight(.semibold))
                Text("macOS asks you again for some of these. You can change them later from the menu bar.")
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            CapabilityList(device: device, explained: true)
            VStack(alignment: .leading, spacing: 8) {
                Toggle("Open Waypoint when you log in", isOn: $login.isOn)
                if let problem = login.problem { Text(problem).font(.callout).foregroundStyle(.orange) }
            }
            HStack(alignment: .center, spacing: 16) {
                StatusHeader(status: device.shown, name: device.account ?? device.name)
                Spacer(minLength: 0)
                Button("Done", action: done)
                    .buttonStyle(.glassProminent)
                    .controlSize(.large)
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(.horizontal, 32)
        .padding(.top, 16)
        .padding(.bottom, 24)
        .onAppear { device.refreshPermissions() }
        // Back from System Settings, where some are allowed.
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in device.refreshPermissions() }
    }
}

/// Opens the window to sign in from, wherever the app says that the person is signed out.
struct SignInButton: View {
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Button {
            openWindow(id: "welcome")
            NSApplication.shared.activate()
        } label: {
            Text("Sign In…").foregroundStyle(.white)
        }
        .buttonStyle(.glassProminent)
    }
}

/// Whether macOS opens the app at login. What macOS says is what is shown, also after it refused.
@MainActor @Observable
final class OpensAtLogin {
    private(set) var problem: String?
    private var enabled = SMAppService.mainApp.status == .enabled
    var isOn: Bool {
        get { enabled }
        set {
            problem = nil
            do { try newValue ? SMAppService.mainApp.register() : SMAppService.mainApp.unregister() } catch { problem = error.localizedDescription }
            enabled = SMAppService.mainApp.status == .enabled
        }
    }
}

extension View {
    /// In the Dock, with a menu bar of its own, while any window that says so is open.
    func inDock() -> some View { modifier(InDock()) }
}

private struct InDock: ViewModifier {
    @MainActor private static var windows = 0

    func body(content: Content) -> some View {
        content
            .onAppear {
                Self.windows += 1
                NSApplication.shared.setActivationPolicy(.regular)
            }
            .onDisappear {
                Self.windows -= 1
                if Self.windows == 0 { NSApplication.shared.setActivationPolicy(.accessory) }
            }
    }
}
