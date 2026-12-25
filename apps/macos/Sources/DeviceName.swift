import Foundation

/// A device's name, as Tower takes one.
enum DeviceName {
    static let rule = "Use lowercase letters, digits and hyphens."

    static func usable(_ name: String) -> Bool { name.wholeMatch(of: /[a-z0-9]+(-[a-z0-9]+)*/) != nil }

    /// One from the name a person gave their device: “Ana’s MacBook Air” is `anas-macbook-air`. None if nothing of it can be used.
    static func made(from name: String) -> String? {
        let plain = name.folding(options: [.diacriticInsensitive, .caseInsensitive, .widthInsensitive], locale: Locale(identifier: "en_US"))
        let words = plain.replacing(/['’]/, with: "").split { !($0.isASCII && ($0.isLetter || $0.isNumber)) }
        let joined = String(words.joined(separator: "-").lowercased().prefix(40)).trimmingCharacters(in: ["-"])
        return usable(joined) ? joined : nil
    }
}
