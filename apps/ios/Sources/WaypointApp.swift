import SwiftUI
import UserNotifications

@main
struct WaypointApp: App {
    @UIApplicationDelegateAdaptor private var delegate: AppDelegate
    @State private var phone = Phone.shared
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Group {
                if phone.needsSignIn { SignIn(phone: phone) } else { Home(phone: phone) }
            }
            .animation(.smooth, value: phone.needsSignIn)
            .sheet(item: $phone.composing) { Composer(message: $0).ignoresSafeArea() }
        }
        .onChange(of: phase, initial: true) { _, now in
            switch now {
            case .active: phone.wake()
            case .background: phone.sleep()
            default: break
            }
        }
    }
}

final class AppDelegate: NSObject, UIApplicationDelegate, @preconcurrency UNUserNotificationCenterDelegate {
    func application(_ application: UIApplication, didFinishLaunchingWithOptions _: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        AppState.isCovered = { application.applicationState != .active }
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        center.setNotificationCategories([UNNotificationCategory(identifier: Handoff.category, actions: [], intentIdentifiers: [])])
        application.registerForRemoteNotifications()
        return true
    }

    // With completion handlers, not `async`: UIKit must be told on the main thread, or it ends the app, and an `async` one here is finished on another.

    /// Only what this phone kept itself is started, by its id: what a notification carries is not taken at its word.
    func userNotificationCenter(_: UNUserNotificationCenter, didReceive response: UNNotificationResponse, withCompletionHandler done: @escaping () -> Void) {
        let id = (response.notification.request.content.userInfo["handoff"] as? String).flatMap(UUID.init)
        Task {
            if let id { await Phone.shared.start(id) }
            done()
        }
    }
    /// Over this app too.
    func userNotificationCenter(
        _: UNUserNotificationCenter, willPresent notification: UNNotification, withCompletionHandler show: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        Phone.shared.readWaiting()
        show(notification.request.content.categoryIdentifier == Handoff.category ? [.banner, .list, .sound] : [.list])
    }
    func application(_: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        Phone.shared.pushToken = token.map { String(format: "%02x", $0) }.joined()
    }
}
