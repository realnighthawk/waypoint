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

final class AppDelegate: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate {
    func application(_ application: UIApplication, didFinishLaunchingWithOptions _: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        AppState.isCovered = { application.applicationState != .active }
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        center.setNotificationCategories([UNNotificationCategory(identifier: Handoff.category, actions: [], intentIdentifiers: [])])
        application.registerForRemoteNotifications()
        return true
    }

    /// Only what this phone kept itself is started, by its id: what a notification carries is not taken at its word.
    nonisolated func userNotificationCenter(_: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        guard let id = (response.notification.request.content.userInfo["handoff"] as? String).flatMap(UUID.init) else { return }
        await Phone.shared.start(id)
    }
    /// Over this app too.
    nonisolated func userNotificationCenter(_: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions {
        await Phone.shared.readWaiting()
        return notification.request.content.categoryIdentifier == Handoff.category ? [.banner, .list, .sound] : [.list]
    }
    func application(_: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        Phone.shared.pushToken = token.map { String(format: "%02x", $0) }.joined()
    }
}
