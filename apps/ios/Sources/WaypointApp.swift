import CarPlay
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
            .alert(phone.problem ?? "", isPresented: Binding { phone.problem != nil } set: { if !$0 { phone.problem = nil } }) {}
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
        center.setNotificationCategories([
            UNNotificationCategory(identifier: Handoff.category, actions: [], intentIdentifiers: []),
            UNNotificationCategory(identifier: Handoff.drivingCategory, actions: [], intentIdentifiers: [], options: .allowInCarPlay),
            SessionAsk.notificationCategory,
        ])
        CFNotificationCenterAddObserver(
            CFNotificationCenterGetDarwinNotifyCenter(), nil, { _, _, _, _, _ in Task { @MainActor in Phone.shared.readWaiting() } }, Handoff.changed as CFString, nil, .deliverImmediately)
        application.registerForRemoteNotifications()
        return true
    }

    // With completion handlers, not `async`: UIKit must be told on the main thread, or it ends the app, and an `async` one here is finished on another.

    /// Only what this phone kept itself is started, by its id: what a notification carries is not taken at its word.
    func userNotificationCenter(_: UNUserNotificationCenter, didReceive response: UNNotificationResponse, withCompletionHandler done: @escaping () -> Void) {
        // An agent's ask, answered on the notification. Approve has unlocked the phone and opened the app already.
        if response.notification.request.content.categoryIdentifier == SessionAsk.category,
           [SessionAsk.approve, SessionAsk.decline].contains(response.actionIdentifier) {
            let accept = response.actionIdentifier == SessionAsk.approve
            let tool = response.notification.request.content.userInfo[SessionAsk.toolKey] as? String
            let id = response.notification.request.content.userInfo[SessionAsk.idKey] as? String
            Task {
                await Phone.shared.answer(accept: accept, session: id, following: tool)
                done()
            }
            return
        }
        let id = (response.notification.request.content.userInfo["handoff"] as? String).flatMap(UUID.init)
        let car = response.targetScene as? CPTemplateApplicationScene
        Task {
            if let id { await Phone.shared.start(id, in: car) }
            done()
        }
    }
    /// Over this app too.
    func userNotificationCenter(
        _: UNUserNotificationCenter, willPresent notification: UNNotification, withCompletionHandler show: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        Phone.shared.readWaiting()
        show(notification.request.content.categoryIdentifier.hasPrefix(Handoff.category) ? [.banner, .list, .sound] : [.list])
    }
    func application(_: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        Phone.shared.pushToken = token.map { String(format: "%02x", $0) }.joined()
    }
}
