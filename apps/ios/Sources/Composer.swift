import MessageUI
import SwiftUI

/// iOS's own sheet for a message: written, and sent only by the person's Send.
struct Composer: UIViewControllerRepresentable {
    let message: Handoff
    @Environment(\.dismiss) private var dismiss

    func makeCoordinator() -> Closer { Closer { dismiss() } }

    func makeUIViewController(context: Context) -> UIViewController {
        guard case .message(let to, let text) = message.action, MFMessageComposeViewController.canSendText() else {
            return UIHostingController(rootView: ContentUnavailableView("This phone can’t send messages", systemImage: "message"))
        }
        let sheet = MFMessageComposeViewController()
        (sheet.recipients, sheet.body, sheet.messageComposeDelegate) = (to, text, context.coordinator)
        return sheet
    }
    func updateUIViewController(_: UIViewController, context _: Context) {}

    final class Closer: NSObject, MFMessageComposeViewControllerDelegate {
        private let close: () -> Void
        init(_ close: @escaping () -> Void) { self.close = close }
        func messageComposeViewController(_: MFMessageComposeViewController, didFinishWith _: MessageComposeResult) { close() }
    }
}
