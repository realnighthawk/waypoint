/// Hears of the link, of what is in use and of the sessions, from Pilot's threads (ADR 0013): each app says what to do with them.
final class Listener: Observer {
    private let link: @Sendable (LinkState) -> Void
    private let used: @Sendable ([InUse]) -> Void
    private let sessions: @Sendable (SessionSigns) -> Void
    init(link: @escaping @Sendable (LinkState) -> Void, used: @escaping @Sendable ([InUse]) -> Void,
         sessions: @escaping @Sendable (SessionSigns) -> Void = { _ in }) {
        (self.link, self.used, self.sessions) = (link, used, sessions)
    }
    func linkChanged(state: LinkState) throws { link(state) }
    func inUse(calls: [InUse]) throws { used(calls) }
    func sessionsChanged(now: SessionSigns) throws { sessions(now) }
}
