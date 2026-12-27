import SwiftUI

struct SignIn: View {
    let phone: Phone
    @Environment(\.webAuthenticationSession) private var browser
    @State private var signingIn = false
    @State private var problem: String?
    @ScaledMetric(relativeTo: .largeTitle) private var mark = 88.0

    var body: some View {
        ScrollView {
            VStack(spacing: 24) {
                Image("Mark").resizable().frame(width: mark, height: mark).clipShape(.rect(cornerRadius: mark * 0.225)).accessibilityHidden(true)
                VStack(spacing: 8) {
                    Text("Let your agents use this iPhone").font(.title.weight(.semibold))
                    Text("Sign in, then choose what they can use. Nothing is allowed until you allow it.").foregroundStyle(.secondary)
                }
                .multilineTextAlignment(.center)
                Text("Your agents will see it as \(phone.name), this phone’s name in Settings > General > About.")
                    .font(.footnote).foregroundStyle(.secondary).multilineTextAlignment(.center)
                if let code = phone.waitingCode {
                    Text("Or add this phone in the Hub with the code **\(code)**.").font(.footnote).foregroundStyle(.secondary).multilineTextAlignment(.center)
                }
                if let problem { Label(problem, systemImage: "exclamationmark.triangle").font(.callout).foregroundStyle(.orange) }
            }
            .padding(.horizontal, 24)
            .padding(.top, 64)
        }
        .scrollBounceBehavior(.basedOnSize)
        .safeAreaInset(edge: .bottom) {
            Button(action: signIn) {
                Group { if signingIn { ProgressView() } else { Text("Sign In").font(.headline).foregroundStyle(Color.onAmber) } }.frame(maxWidth: .infinity)
            }
            .buttonStyle(.glassProminent)
            .tint(.amber)
            .controlSize(.extraLarge)
            .disabled(signingIn)
            .padding(24)
        }
    }

    private func signIn() {
        (signingIn, problem) = (true, nil)
        Task {
            defer { signingIn = false }
            do {
                try await phone.signIn(in: browser)
                if !phone.needsSignIn { await phone.turn(on: true) }
            } catch { problem = error.localizedDescription }
        }
    }
}
