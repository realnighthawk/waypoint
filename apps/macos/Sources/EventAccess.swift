import EventKit
import os

/// The permission for one kind of thing EventKit keeps, and the store to use it with.
final class EventAccess: @unchecked Sendable {
    // EKEventStore is safe to use from any thread; it is only marked otherwise.
    let store = EKEventStore()
    private let kind: EKEntityType
    /// Granted while the app runs. EventKit goes on giving the status it read first, so the person's yes is remembered here. Taking the
    /// permission away in the system's settings quits the app, so this is never out of date.
    private let granted = OSAllocatedUnfairLock(initialState: false)

    init(_ kind: EKEntityType) { self.kind = kind }

    var allowed: Bool { granted.withLock { $0 } || EKEventStore.authorizationStatus(for: kind) == .fullAccess }

    func ask() async -> Bool {
        let yes = (try? await kind == .event ? store.requestFullAccessToEvents() : store.requestFullAccessToReminders()) ?? false
        if yes {
            store.reset() // it was opened without the permission, and would go on finding nothing
            granted.withLock { $0 = true }
        }
        return yes
    }
}
