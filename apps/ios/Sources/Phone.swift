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
    /// What this phone is following for an agent, if anything (ADR 0006).
    private(set) var following: Following?
    /// An agent's ask to do something here, waiting for the person's answer, if any (ADR 0006).
    private(set) var asking: Asking?
    /// An agent's progress showing on this phone now, if any (ADR 0006).
    private(set) var progressing: Progress?
    /// A message to look over and send.
    var composing: Handoff?
    /// Why the last one could not be started.
    var problem: String?
    private static func said(_ error: any Error) -> String { if case CapabilityError.Failed(let reason) = error { reason } else { error.localizedDescription } }
    @ObservationIgnored private(set) var records: Records!

    var pushToken: String? { didSet { if pushToken != oldValue { Task { await arrangeWaking() } } } }
    var needsSignIn: Bool { link == .signedOut }

    @ObservationIgnored private var pilot: Pilot?
    /// Reads sessions while the phone is shown or a session runs, so an ask shows and a session's end is noticed (ADR 0006).
    @ObservationIgnored private var sessionPoll: Task<Void, Never>?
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
    /// The session whose sign shows on the Lock Screen and in the Dynamic Island (ADR 0006 decision 2), so a new one gets its own.
    @ObservationIgnored private var signFor: String?
    /// The step the sign shows, for progress.
    @ObservationIgnored private var signStep: String?
    /// The signs whose addresses this process says to Pilot, so each is listened to once.
    @ObservationIgnored private var carrying: Set<String> = []
    /// Who asked for the session the person accepted, for its sign: the session itself does not say.
    @ObservationIgnored private var acceptedFrom: String?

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
        pollSessions()
        Task {
            await readNotificationPermission()
            await records.refresh()
        }
    }

    /// Off the screen: iOS will stop this app where it stands, so it lets go of the link and its database first — unless a
    /// session is running, which background location keeps alive and whose link must stay for it to say what it follows (ADR 0006).
    func sleep() {
        // Kept for the session; let go of once it ends (`refreshSessions`), or the extension a call wakes waits on this one's database.
        if LocationTracking.shared.running || answering { return sleepsWhenDone = true }
        // An agent's progress showing: kept for it too. Nothing keeps the app running for it as location does, so it has the time iOS
        // gives an app finishing something, which a glance at the Home Screen or the Dynamic Island stays within.
        if progressing != nil {
            if showingFor == .invalid { showingFor = UIApplication.shared.beginBackgroundTask { [weak self] in self?.endShowingFor() } }
            return sleepsWhenDone = true
        }
        sleepsWhenDone = false
        sessionPoll?.cancel()
        sessionPoll = nil
        let task = UIApplication.shared.beginBackgroundTask()
        (pilot, inUse) = (nil, [])
        Task {
            try? await Task.sleep(for: .milliseconds(500)) // Pilot ends on threads of its own
            UIApplication.shared.endBackgroundTask(task)
        }
    }

    private func start() {
        (pilot, inUse) = (nil, []) // the old one lets go first
        Station.readName()
        name = Station.name
        do {
            pilot = try Station.start(Listener { [weak self] link in
                Task { @MainActor in await self?.linkChanged(to: link) }
            } used: { [weak self] calls in
                Task { @MainActor in await self?.used(calls) }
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

    /// Reads sessions every couple of seconds while they may change, so an ask shows and a session's end is noticed.
    private func pollSessions() {
        guard sessionPoll == nil else { return }
        sessionPoll = Task { [weak self] in
            while !Task.isCancelled {
                await self?.refreshSessions()
                try? await Task.sleep(for: .seconds(2))
            }
        }
    }

    /// What this phone is following or showing for an agent, and any ask waiting for the person, as Pilot says it (ADR 0006).
    func refreshSessions() async {
        struct Answer: Decodable { let session: Following?; let ask: Asking?; let progress: Progress? }
        // Not read this time: nothing is known to have changed, so nothing is ended for it. The next reading is two seconds away.
        guard let pilot, let said = try? await pilot.request(method: "GET", path: "/api/sessions", body: nil),
              let answer = try? Wire.decoder.decode(Answer.self, from: Data(said.utf8))
        else { return }
        (following, asking, progressing) = (answer.session, answer.ask, answer.progress)
        // The session ended or was stopped: stop keeping location flowing, so the phone can sleep again.
        if answer.session == nil, !answering, LocationTracking.shared.running { LocationTracking.shared.end() }
        await showSign(for: Self.sign(following: answer.session, progress: answer.progress, by: acceptedFrom))
        // The session it was kept for has ended with the app off the screen: let go of Pilot as leaving the screen would have.
        if answer.progress == nil { endShowingFor() }
        if answer.session == nil, answer.progress == nil, answer.ask == nil, sleepsWhenDone, !answering, !onScreen { sleep() }
    }

    /// What the sign says of the session running now, a follow or an agent's progress; none if neither runs.
    private struct Sign: Equatable {
        let id, headline, symbol: String
        let seconds: Int
        let step: String?
    }

    private static func sign(following: Following?, progress: Progress?, by agent: String?) -> Sign? {
        let by = agent.map(Agent.name(of:)) ?? "An agent"
        if let now = following {
            return Sign(id: now.id, headline: "\(by) is following \(now.said)", symbol: now.tool.hasPrefix("location__") ? "location.fill" : "eye.fill",
                        seconds: now.seconds, step: nil)
        }
        if let now = progress {
            return Sign(id: now.id, headline: "\(by) is reporting progress", symbol: "text.bubble.fill", seconds: now.seconds, step: now.text)
        }
        return nil
    }

    /// Shows the sign while a session runs, with its latest step, and takes it down when it ends. A sign is started only with the
    /// app on the screen, as iOS asks: the person has just accepted there.
    private func showSign(for now: Sign?) async {
        if let now, signFor == now.id {
            if now.step != signStep {
                signStep = now.step
                await Self.update(signs: now.step)
            }
            return
        }
        guard signFor != now?.id else { return }
        (signFor, signStep) = (nil, nil)
        await Self.takeDownSigns()
        guard let now, ActivityAuthorizationInfo().areActivitiesEnabled else { return }
        let attributes = SessionActivity(session: now.id, key: SessionActivity.newKey(), headline: now.headline,
                                         endsAt: .now.addingTimeInterval(TimeInterval(now.seconds)), symbol: now.symbol)
        let content = ActivityContent(state: SessionActivity.ContentState(step: now.step), staleDate: attributes.endsAt)
        // iOS starts one only with the app on the screen; refused, it is asked again on the next reading, until it shows. Updated by push
        // if iOS lets it be, else by the app alone, as before.
        guard let sign = (try? Activity.request(attributes: attributes, content: content, pushType: .token))
            ?? (try? Activity.request(attributes: attributes, content: content)) else { return }
        (signFor, signStep) = (now.id, now.step)
        carry(sign)
    }

    /// Says where the sign is, so Tower posts the session's steps to it, sealed with its key, and they reach the Lock Screen while the phone
    /// sleeps (ADR 0007 decision 2). iOS may give it another address while it shows; each is said.
    private func carry(_ sign: Activity<SessionActivity>) {
        guard let key = sign.attributes.key, carrying.insert(sign.id).inserted else { return }
        let session = sign.attributes.session
        Task { [weak self] in
            for await token in sign.pushTokenUpdates {
                await self?.carry(session: session, token: token.map { String(format: "%02x", $0) }.joined(), key: key)
            }
        }
    }

    private func carry(session: String, token: String, key: String) async {
        let activity = #"{"token":"\#(token)","development":\#(Station.isDevelopment)}"#
        // The front may be a moment away, as the phone has just changed networks, say: a few tries, then the app shows the steps alone.
        for attempt in 0..<3 {
            if attempt > 0 { try? await Task.sleep(for: .seconds(2)) }
            guard let pilot, let address = try? await pilot.activityAddress(activity: activity) else { continue }
            let body = String(decoding: (try? JSONEncoder().encode(["id": session, "address": address, "key": key])) ?? Data(), as: UTF8.self)
            if (try? await pilot.request(method: "POST", path: "/api/sessions/carry", body: body)) != nil { return }
        }
    }

    /// Every sign this app shows, also one left from before the app was last stopped.
    nonisolated private static func takeDownSigns() async {
        for sign in Activity<SessionActivity>.activities { await sign.end(nil, dismissalPolicy: .immediate) }
    }

    /// The sign of one session, by its id, whichever process put it up.
    nonisolated private static func takeDownSign(of session: String) async {
        for sign in Activity<SessionActivity>.activities where sign.attributes.session == session {
            await sign.end(nil, dismissalPolicy: .immediate)
        }
    }

    /// The sign showing now, with the agent's latest step.
    nonisolated private static func update(signs step: String?) async {
        for sign in Activity<SessionActivity>.activities {
            await sign.update(ActivityContent(state: SessionActivity.ContentState(step: step), staleDate: sign.content.staleDate))
        }
    }

    /// The person answered an ask on its notification. The app may have only just started, so its link and the ask Tower offers it
    /// again may be a moment away: it waits for the ask a little, then answers it as the buttons in the app do.
    func answer(accept: Bool, following tool: String? = nil) async {
        answering = true
        // iOS stops an app moments after the phone locks unless something keeps it running, and the ask may take a while to reach
        // a cold start. Approving a follow of location begins it now, while the app is on the screen as iOS asks, which keeps the
        // app running until the ask is here; any other answer has the few seconds iOS gives an app finishing something.
        if accept, tool?.hasPrefix("location__") == true { LocationTracking.shared.begin() }
        let finishing = UIApplication.shared.beginBackgroundTask()
        defer { UIApplication.shared.endBackgroundTask(finishing) }
        if pilot == nil { start() }
        pollSessions()
        // Started cold, linking and being offered the ask again can take a while.
        for _ in 0..<120 where asking == nil {
            try? await Task.sleep(for: .milliseconds(250))
            await refreshSessions()
        }
        if asking != nil { // else it ended meanwhile: nothing to answer
            if accept { await acceptSession() } else { await stopSession() }
        }
        answering = false
        // Begun for an ask that never came: nothing to keep location flowing for.
        if following == nil, LocationTracking.shared.running { LocationTracking.shared.end() }
        // Off the screen meanwhile, with no session to keep it for: let go of Pilot, as leaving the screen does.
        if sleepsWhenDone || !onScreen, !LocationTracking.shared.running { sleep() }
    }

    /// The person accepts the ask waiting for them, so its session runs. A location follow starts keeping location flowing
    /// first, so the session has fixes to say from its very first poll.
    func acceptSession() async {
        acceptedFrom = asking?.agent
        if asking?.tool.hasPrefix("location__") == true { LocationTracking.shared.begin() }
        _ = try? await pilot?.request(method: "POST", path: "/api/sessions/accept", body: nil)
        await refreshSessions()
    }

    /// The person ends what is being followed, or declines the ask waiting for them.
    func stopSession() async {
        // Pilot first, so the agent hears the person stopped it; tracking then ends, and a watch ending by itself would say otherwise.
        _ = try? await pilot?.request(method: "POST", path: "/api/sessions/stop", body: nil)
        LocationTracking.shared.end()
        await refreshSessions()
    }

    /// The person stops one session by its id, from its Live Activity (ADR 0007 decision 3). iOS may have started the app only for
    /// this, so Pilot is started if it is not running: it tells Tower now, or when it next links, whether or not it ran the session.
    func stopSession(_ id: String) async {
        let finishing = UIApplication.shared.beginBackgroundTask()
        defer { UIApplication.shared.endBackgroundTask(finishing) }
        if pilot == nil { start() }
        let body = String(decoding: (try? JSONEncoder().encode(["id": id])) ?? Data(), as: UTF8.self)
        _ = try? await pilot?.request(method: "POST", path: "/api/sessions/stop", body: body)
        // Its sign goes at once: a process started only for this never showed it, so it would not take it down by itself.
        await Self.takeDownSign(of: id)
        if signFor == id { (signFor, signStep) = (nil, nil) }
        LocationTracking.shared.end()
        await refreshSessions()
        // Started only for this, off the screen: long enough for Pilot to link and say it, then let go as leaving the screen does.
        if !onScreen, following == nil, progressing == nil {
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
