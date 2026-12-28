import AuthenticationServices
import Foundation
import SwiftUI

/// What each of Waypoint's Apple apps does with its Pilot the same way (ADR 0014).
enum Waypoint {
    /// The apps' own scheme, in which the browser returns the person after signing in.
    static let scheme = "org.nighthawklabs.waypoint"

    /// Starts this device's Pilot, keeping its data in `folder` and sealing it with the key in this device's keychain.
    static func start(in folder: URL, device: String, kind: String, tower: String, wakeUrl: String? = nil, stopped: Bool,
                      offers: [Offer], interface: (any InterfaceAdapter)? = nil, observer: any Observer) throws -> Pilot {
        let settings = Settings(dataDir: folder.path(percentEncoded: false), secretKey: try SecretKey.load(), deviceId: device, kind: kind,
                                towerUrl: tower, signInRedirect: "\(scheme):/signed-in", wakeUrl: wakeUrl, stopped: stopped)
        return try Pilot.start(settings: settings, offers: offers, interface: interface, observer: observer)
    }

    /// Takes the person through signing in, in the browser (ADR 0009): the address it returned them with, for `finishSignIn`; none if
    /// they closed it, which is an answer, not a problem.
    static func signIn(with pilot: Pilot, in browser: WebAuthenticationSession) async throws -> String? {
        guard let url = URL(string: try await pilot.signIn()) else { throw failed("Pilot gave no address to sign in at") }
        do {
            return try await browser.authenticate(using: url, callback: .customScheme(scheme), additionalHeaderFields: [:]).absoluteString
        } catch ASWebAuthenticationSessionError.canceledLogin { return nil } catch is CancellationError { return nil }
    }

    /// The capabilities allowed now. One whose permission changed since `before` is opened again, so its tools are offered, or not.
    static func allowed(_ capabilities: [any Permitted], since before: Set<String>, on pilot: Pilot?) -> Set<String> {
        let now = Set(capabilities.filter(\.allowed).map(\.name))
        for changed in now.symmetricDifference(before) { pilot?.reopen(name: changed) }
        return now
    }
}
