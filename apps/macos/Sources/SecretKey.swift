import Foundation
import Security

/// The key that seals credentials Pilot stores, kept in this Mac's keychain and made the first time.
enum SecretKey {
    private static var item: [CFString: Any] {
        [kSecClass: kSecClassGenericPassword, kSecAttrService: Bundle.main.bundleIdentifier ?? "org.nighthawklabs.waypoint", kSecAttrAccount: "secret-key"]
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
