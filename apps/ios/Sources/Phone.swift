import ActivityKit
import AuthenticationServices
import Observation
import SwiftUI
import UserNotifications

/// This phone as a Waypoint device. While the app is on the screen it holds the link itself; otherwise the phone sleeps, and a notification wakes it
/// (NotificationService).
@MainActor @Observable
final class Phone {
    static let shared = Phone()

    private(set) var isOn = Station.isOn
    private(set) var link = LinkState.connecting
    /// Signed out, and waiting to be added in the Hub with this code (ADR 0009); the phone may still be signed in here.
    private(set) var waitingCode: String?
    private(set) var account: String?
    private(set) var inUse: [InUse] = []
    private(set) var allowed: Set<String> = []
    /// Whether iOS lets a notification wake this phone. Unknown until asked.
    private(set) var canNotify: Bool?
    private(set) var name = Station.name
    let capabilities = Station.capabilities
    /// What agents prepared, for the person to start.
    private(set) var waiting = Handoff.waiting
    /// Alarms agents set, which are in no other list.
    private(set) var alarms: [AlarmsCapability.Kept] = []
    /// Agents' asks waiting for the person, and the sessions running, as Pilot tells them (ADR 0011, 0013).
    private(set) var sessions = SessionSigns(seq: 0, asks: [], running: [])
    /// A message to look over and send.
    var composing: Handoff?
    /// Why the last one could not be started.
    var problem: String?
    private static func said(_ error: any Error) -> String { if case CapabilityError.Failed(let reason) = error { reason } else { error.localizedDescription } }
    @ObservationIgnored private(set) var records: Records!

    var pushToken: String? { didSet { if pushToken != oldValue { Task { await arrangeWaking() } } } }
    var needsSignIn: Bool { link == .signedOut }

    @ObservationIgnored private var pilot: Pilot?
    /// Off the screen while a session ran, so Pilot was kept for it: let go of it when the session ends.
    @ObservationIgnored private var sleepsWhenDone = false
    /// Answering an ask from its notification: Pilot is kept until it is answered, however soon the person locks the phone.
    @ObservationIgnored private var answering = false
    /// The time iOS gives the app to keep showing an agent's progress off the screen, while it does.
    @ObservationIgnored private var showingFor = UIBackgroundTaskIdentifier.invalid
    private func endShowingFor() {
        guard showingFor != .invalid else { return }
        UIApplication.shared.endBackgroundTask(showingFor)
        showingFor = .invalid
    }
    private var onScreen: Bool { UIApplication.shared.applicationState == .active }
    /// The signs whose addresses this process says to Pilot, so each is listened to once.
    @ObservationIgnored private var carrying: Set<String> = []

    private init() {
        records = Records { [weak self] method, path, body in
            guard let pilot = self?.pilot else { throw failed("Waypoint is not running") }
            return try await pilot.request(method: method, path: path, body: body)
        }
        StopSession.stop = { session in await Phone.shared.stopSession(session) }
    }

    /// On the screen again.
    func wake() {
        endShowingFor()
        // Turned in Control Center meanwhile, perhaps while this app stayed on the screen.
        if pilot == nil || isOn != Station.isOn {
            isOn = Station.isOn
            start()
        }
        refreshPermissions()
        readWaiting()
        Task {
            await readNotificationPermission()
            await records.refresh()
        }
    }

    /// Off the screen: iOS will stop this app where it stands, so it lets go of the link and its database first — unless a
    /// session is running, which background location keeps alive and whose link must stay for it to say what it follows (ADR 0006).
    func sleep() {
        // Kept for the session; let go of once it ends (`told`), or the extension a call wakes waits on this one's database.
        if LocationTracking.shared.running || answering { return sleepsWhenDone = true }
        // An agent's progress showing: kept for it too. Nothing keeps the app running for it as location does, so it has the time iOS
        // gives an app finishing something, which a glance at the Home Screen or the Dynamic Island stays within.
        if sessions.running.contains(where: { $0.mode == .progress }) {
            if showingFor == .invalid { showingFor = UIApplication.shared.beginBackgroundTask { [weak self] in self?.endShowingFor() } }
            return sleepsWhenDone = true
        }
        sleepsWhenDone = false
        let task = UIApplication.shared.beginBackgroundTask()
        (pilot, inUse) = (nil, [])
        Task {
            try? await Task.sleep(for: .milliseconds(500)) // Pilot ends on threads of its own
            UIApplication.shared.endBackgroundTask(task)
        }
    }

    private func start() {
        (pilot, inUse, sessions) = (nil, [], SessionSigns(seq: 0, asks: [], running: [])) // the old one lets go first
        Station.readName()
        name = Station.name
        do {
            pilot = try Station.start(Listener { [weak self] link in
                Task { @MainActor in await self?.linkChanged(to: link) }
            } used: { [weak self] calls in
                Task { @MainActor in await self?.used(calls) }
            } sessions: { [weak self] now in
                Task { @MainActor in await self?.told(now) }
            })
        } catch { link = .down(reason: error.localizedDescription) }
        // A sign put up by an earlier run of the app, which iOS stopped since: iOS gives its next address to this one, which says it too.
        for sign in Activity<SessionActivity>.activities { carry(sign) }
    }

    private func used(_ calls: [InUse]) async {
        inUse = calls
        readWaiting()
        await records.refresh()
        guard calls.isEmpty, let last = records.calls.first else { return }
        let use = LastUse(said: last.sentence, at: last.at)
        if use != Station.lastUse { Station.lastUse = use; Station.redraw() }
    }

    private func linkChanged(to now: LinkState) async {
        // Waiting to be added in the Hub is being signed out, with a code to be added by: everything here takes it as signed out.
        var now = now
        if case .waiting(let code) = now { (waitingCode, now) = (code, .signedOut) } else if now != .connecting { waitingCode = nil }
        // Dialing again after a moment away is nothing to show.
        if now != .connecting || needsSignIn { link = now }
        account = try? await pilot?.account()
        if now == .linked || now == .signedOut { Station.isSignedIn = now == .linked; Station.redraw() }
        if now == .linked { await arrangeWaking() }
    }

    func turn(on: Bool) async {
        if on { _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .carPlay]) }
        await readNotificationPermission()
        (Station.isOn, isOn) = (on, on)
        Station.redraw()
        start()
    }

    /// Told by Pilot (ADR 0013). One told before another may arrive after it, so the latest is kept.
    private func told(_ now: SessionSigns) async {
        guard now.seq > sessions.seq else { return }
        sessions = now
        // Location flows while any follow of it runs or is accepted, and stops once none does, so the phone can sleep again.
        if !needsLocation, !answering, LocationTracking.shared.running { LocationTracking.shared.end() }
        await showSigns()
        // The session it was kept for has ended with the app off the screen: let go of Pilot as leaving the screen would have.
        if !sessions.running.contains(where: { $0.mode == .progress }) { endShowingFor() }
        if sessions.running.isEmpty, sessions.asks.isEmpty, sleepsWhenDone, !answering, !onScreen { sleep() }
    }

    /// A follow of this phone's location runs, or waits for the person.
    private var needsLocation: Bool { (sessions.running + sessions.asks).contains { Self.followsLocation($0) } }
    private static func followsLocation(_ sign: SessionSign) -> Bool { sign.mode == .follow && sign.connection == "location" }

    /// A sign for each session running, on the Lock Screen and in the Dynamic Island (ADR 0011): put up for a new one, its step updated,
    /// taken down when it ends. iOS starts one only with the app on the screen, and only so many: one it refuses shows in the app alone,
    /// and is asked for again on the next change.
    private func showSigns() async {
        let running = Dictionary(sessions.running.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        for sign in Activity<SessionActivity>.activities {
            guard let now = running[sign.attributes.session] else {
                await sign.end(nil, dismissalPolicy: .immediate)
                continue
            }
            if sign.content.state.step != now.step || sign.content.state.sealed != nil {
                await sign.update(ActivityContent(state: SessionActivity.ContentState(step: now.step), staleDate: sign.content.staleDate))
            }
        }
        let shown = Set(Activity<SessionActivity>.activities.map(\.attributes.session))
        guard ActivityAuthorizationInfo().areActivitiesEnabled else { return }
        for now in sessions.running where !shown.contains(now.id) {
            let endsAt = now.endsAt ?? .now.addingTimeInterval(TimeInterval(now.seconds))
            let symbol = now.mode == .progress ? "text.bubble.fill" : Self.followsLocation(now) ? "location.fill" : "eye.fill"
            let attributes = SessionActivity(session: now.id, key: SessionActivity.newKey(), headline: now.headline, endsAt: endsAt, symbol: symbol)
            let content = ActivityContent(state: SessionActivity.ContentState(step: now.step), staleDate: endsAt)
            // Updated by push if iOS lets it be, else by the app alone.
            guard let sign = (try? Activity.request(attributes: attributes, content: content, pushType: .token))
                ?? (try? Activity.request(attributes: attributes, content: content)) else { continue }
            carry(sign)
        }
    }

    /// Says where the sign is, so Tower posts the session's steps to it, sealed with its key, and they reach the Lock Screen while the phone
    /// sleeps (ADR 0007 decision 2). iOS may give it another address while it shows; each is said.
    private func carry(_ sign: Activity<SessionActivity>) {
        guard let key = sign.attributes.key, carrying.insert(sign.id).inserted else { return }
        let session = sign.attributes.session
        Task { [weak self] in
            for await token in sign.pushTokenUpdates {
                let activity = #"{"token":"\#(token.map { String(format: "%02x", $0) }.joined())","development":\#(Station.isDevelopment)}"#
                // Not said: the app shows the steps alone, as before.
                try? await self?.pilot?.carry(session: session, activity: activity, key: key)
            }
        }
    }

    /// The person answered an ask on its notification. The app may have only just started, so its link and the ask Tower offers it
    /// again may be a moment away: it waits for the ask a little, then answers it as the buttons in the app do.
    func answer(accept: Bool, session id: String?, following tool: String? = nil) async {
        answering = true
        // iOS stops an app moments after the phone locks unless something keeps it running, and the ask may take a while to reach
        // a cold start. Approving a follow of location begins it now, while the app is on the screen as iOS asks, which keeps the
        // app running until the ask is here; any other answer has the few seconds iOS gives an app finishing something.
        if accept, tool?.hasPrefix("location__") == true { LocationTracking.shared.begin() }
        let finishing = UIApplication.shared.beginBackgroundTask()
        defer { UIApplication.shared.endBackgroundTask(finishing) }
        if pilot == nil { start() }
        // Started cold, linking and being offered the ask again can take a while; Pilot tells of it when it comes.
        let asked = { [weak self] in self?.sessions.asks.first { id == nil || $0.id == id } }
        for _ in 0..<120 where asked() == nil { try? await Task.sleep(for: .milliseconds(250)) }
        if let ask = asked() { // else it ended meanwhile: nothing to answer
            if accept { await acceptSession(ask) } else { await stopSession(ask.id) }
        }
        answering = false
        // Begun for an ask that never came: nothing to keep location flowing for.
        if !needsLocation, LocationTracking.shared.running { LocationTracking.shared.end() }
        // Off the screen meanwhile, with no session to keep it for: let go of Pilot, as leaving the screen does.
        if sleepsWhenDone || !onScreen, !LocationTracking.shared.running { sleep() }
    }

    /// The person accepts an ask, so its session runs. A location follow starts keeping location flowing first, so the session has fixes to
    /// say from its very first reading.
    func acceptSession(_ ask: SessionSign) async {
        if Self.followsLocation(ask) { LocationTracking.shared.begin() }
        await pilot?.accept(id: ask.id)
    }

    /// The person stops one session, or declines one ask, by its id: from the app or its Live Activity (ADR 0007 decision 3). iOS may
    /// have started the app only for this, so Pilot is started if it is not running: it tells Tower now, or when it next links, whether or
    /// not it ran the session.
    func stopSession(_ id: String) async {
        let finishing = UIApplication.shared.beginBackgroundTask()
        defer { UIApplication.shared.endBackgroundTask(finishing) }
        if pilot == nil { start() }
        await pilot?.stop(id: id)
        // Its sign goes at once: a process started only for this never showed it, so it would not take it down by itself.
        for sign in Activity<SessionActivity>.activities where sign.attributes.session == id { await sign.end(nil, dismissalPolicy: .immediate) }
        // Started only for this, off the screen: long enough for Pilot to link and say it, then let go as leaving the screen does.
        if !onScreen, sessions.running.allSatisfy({ $0.id == id }) {
            for _ in 0..<40 where link != .linked { try? await Task.sleep(for: .milliseconds(250)) }
            try? await Task.sleep(for: .seconds(1))
            sleepsWhenDone = true
            sleep()
        }
    }

    func readWaiting() {
        (waiting, alarms) = (Handoff.waiting, (try? AlarmsCapability.waiting()) ?? [])
        CarScene.current?.show(waiting)
    }

    func cancel(_ alarm: AlarmsCapability.Kept) {
        try? AlarmsCapability.cancel(alarm.id)
        readWaiting()
    }

    /// From a car, in the car: what opens must open on its screen.
    func start(_ id: UUID, in car: UIScene? = nil) async {
        guard let handoff = Handoff.waiting.first(where: { $0.id == id }) else { return readWaiting() }
        switch handoff.action {
        case .open(let url):
            let opened = if let car { await car.open(url, options: nil) } else { await UIApplication.shared.open(url) }
            guard opened else { return problem = url.scheme == "googlegmail" ? "Gmail isn’t on this phone." : "Nothing on this phone could open this." }
        case .play(let songs, let page):
            do { try await Music.play(songs: songs) } catch {
                // No subscription, say. The page has what can be had without one.
                if let page, await UIApplication.shared.open(page) { break }
                return problem = Self.said(error)
            }
        case .playlist(let name): do { try await Music.play(playlist: name) } catch { return problem = Self.said(error) }
        case .message: composing = handoff
        }
        dismiss(id)
    }

    func dismiss(_ id: UUID) {
        Handoff.done(id)
        readWaiting()
    }

    /// Gets the address that wakes this phone, and tells Tower. It changes when iOS gives the app a new push token, or the hub a new key.
    private func arrangeWaking() async {
        guard let pushToken, let pilot, link == .linked else { return }
        let development = Station.isDevelopment
        let known = "\(development) \(pushToken) \(account ?? "")"
        guard Station.wakeURL == nil || Station.choices.string(forKey: "wake-for") != known else { return }
        guard let url = try? await pilot.wakeAddress(phone: #"{"token":"\#(pushToken)","development":\#(development)}"#) else { return }
        Station.wakeURL = url
        Station.choices.set(known, forKey: "wake-for")
        start()
    }

    /// Signs in through the browser. Closing it is an answer, not a problem.
    func signIn(in browser: WebAuthenticationSession) async throws {
        guard let pilot, let url = URL(string: try await pilot.signIn()) else { throw failed("Waypoint is not running") }
        do {
            let returned = try await browser.authenticate(using: url, callback: .customScheme(Station.scheme), additionalHeaderFields: [:])
            // The app may have slept while the browser was open.
            if self.pilot == nil { start() }
            try await (self.pilot ?? pilot).finishSignIn(returned: returned.absoluteString)
            link = .connecting
        } catch ASWebAuthenticationSessionError.canceledLogin {} catch is CancellationError {}
    }

    func signOut() async throws {
        try await pilot?.signOut()
        (Station.wakeURL, account) = (nil, nil)
        start()
    }

    func allow(_ capability: any OnDevice) async {
        if !(await capability.ask()) { openSettings() } // refused, now or before: only there can it be changed
        refreshPermissions()
    }

    func openSettings() { UIApplication.shared.open(URL(string: UIApplication.openSettingsURLString)!) }

    private func refreshPermissions() {
        let now = Set(capabilities.filter(\.allowed).map(\.name))
        for changed in now.symmetricDifference(allowed) { pilot?.reopen(name: changed) }
        (allowed, Station.allowed) = (now, now)
    }

    private func readNotificationPermission() async {
        let status = await UNUserNotificationCenter.current().notificationSettings().authorizationStatus
        canNotify = status == .notDetermined ? nil : status == .authorized || status == .provisional
    }
}

extension Phone {
    /// How it stands, in words. “Connected” only when agents can reach it.
    var standing: (title: String, detail: String) {
        guard isOn else { return ("Off", "Agents can’t reach this phone.") }
        if let use = inUse.first { return ("In use", use.sentence) }
        switch link {
        case .linked where canNotify == false: return ("Connected while open", "Allow notifications, so agents can also reach this phone when it’s locked.")
        case .linked: return ("Connected", "Agents can reach this phone, also when it’s locked. You’ll see each time they do.")
        case .connecting: return ("Connecting", "")
        case .down(let reason): return ("Can’t connect", reason)
        case .notTheTower: return ("Can’t connect", "Another Tower answered than the one this phone knows.")
        case .signedOut, .waiting: return ("Signed out", "")
        }
    }
    var isReady: Bool { isOn && link == .linked }
}
