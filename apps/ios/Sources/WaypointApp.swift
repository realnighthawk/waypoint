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

final class AppDelegate: NSObject, UIApplicationDelegate {
    func application(_ application: UIApplication, didFinishLaunchingWithOptions _: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        AppState.isCovered = { application.applicationState != .active }
        application.registerForRemoteNotifications()
        return true
    }
    func application(_: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        Phone.shared.pushToken = token.map { String(format: "%02x", $0) }.joined()
    }
}
