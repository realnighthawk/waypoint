import Foundation
import Security

/// The key that seals credentials Pilot stores, kept in this device's keychain and made the first time.
enum SecretKey {
    private static var item: [CFString: Any] {
        let item: [CFString: Any] = [kSecClass: kSecClassGenericPassword, kSecAttrAccount: "secret-key"]
        // On a phone the app and its extension share it, by a group they are both signed for.
        guard let shared = Bundle.main.object(forInfoDictionaryKey: "KeychainGroup") as? String else {
            return item.merging([kSecAttrService: Bundle.main.bundleIdentifier ?? "org.nighthawklabs.waypoint"]) { $1 }
        }
        return item.merging([kSecAttrService: "org.nighthawklabs.waypoint", kSecAttrAccessGroup: shared]) { $1 }
    }

    static func load() throws -> String {
        var found: CFTypeRef?
        let status = SecItemCopyMatching(item.merging([kSecReturnData: true]) { $1 } as CFDictionary, &found)
        if status == errSecSuccess, let data = found as? Data { return String(decoding: data, as: UTF8.self) }
        // Only when there is none: a key that could not be read must not be replaced, or what it sealed is lost.
        guard status == errSecItemNotFound else { throw KeychainError(status: status) }
        var bytes = Data(count: 32)
        let made = bytes.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, 32, $0.baseAddress!) }
        guard made == errSecSuccess else { throw KeychainError(status: made) }
        let key = bytes.base64EncodedString()
        let saved = SecItemAdd(item.merging([
            kSecValueData: Data(key.utf8), kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]) { $1 } as CFDictionary, nil)
        guard saved == errSecSuccess else { throw KeychainError(status: saved) }
        return key
    }

    struct KeychainError: LocalizedError {
        let status: OSStatus
        var errorDescription: String? { "The keychain: \(SecCopyErrorMessageString(status, nil) as String? ?? "error \(status)")" }
    }
}
