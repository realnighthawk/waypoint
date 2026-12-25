import Contacts
import Foundation

/// The people this phone knows, looked up by name. There is no listing them all.
final class ContactsCapability: OnDevice {
    let name = "contacts"
    let title = "Contacts"
    let symbol = "person.crop.circle"
    let summary = "Look up someone’s number or address by name."
    let privacyPane: String? = nil

    static let definitions = """
    [{"name":"find_contact","title":"Find a contact",
      "description":"People in this phone's contacts whose name matches, with their phone numbers, email and postal addresses. When several match, ask the person which one they mean.",
      "inputSchema":{"type":"object","properties":{"name":{"type":"string","minLength":2,"description":"A name or part of one"}},"required":["name"],"additionalProperties":false},
      "annotations":{"readOnlyHint":true,"openWorldHint":false}}]
    """

    struct Found: Encodable { let people: [Person]; let more: Bool }
    struct Person: Encodable { let name: String; let organization: String?; let phones, emails, addresses: [Labeled] }
    struct Labeled: Encodable { let label: String?; let value: String }
    private struct Query: Decodable { let name: String }

    static var mayRead: Bool { [.authorized, .limited].contains(CNContactStore.authorizationStatus(for: .contacts)) }
    var allowed: Bool { Self.mayRead }
    func ask() async -> Bool { (try? await CNContactStore().requestAccess(for: .contacts)) == true || Self.mayRead }

    func about(tool: String, arguments: String) throws -> String? { (try? Wire.decoder.decode(Query.self, from: Data(arguments.utf8))).map { "your contacts for “\($0.name)”" } }

    func run(_ tool: String, _ input: Data) async throws -> any Encodable {
        guard tool == "find_contact" else { throw failed("no tool named \(tool)") }
        let name = try Wire.decoder.decode(Query.self, from: input).name.trimmingCharacters(in: .whitespaces)
        guard name.count >= 2 else { throw failed("name takes at least two letters") }
        let keys = [CNContactFormatter.descriptorForRequiredKeys(for: .fullName)]
            + [CNContactOrganizationNameKey, CNContactPhoneNumbersKey, CNContactEmailAddressesKey, CNContactPostalAddressesKey].map { $0 as any CNKeyDescriptor }
        let found = try CNContactStore().unifiedContacts(matching: CNContact.predicateForContacts(matchingName: name), keysToFetch: keys)
        let people = found.prefix(10).map { one in
            Person(
                name: CNContactFormatter.string(from: one, style: .fullName) ?? one.organizationName, organization: one.organizationName.isEmpty ? nil : one.organizationName,
                phones: one.phoneNumbers.map { Labeled(label: Self.word($0.label), value: $0.value.stringValue) },
                emails: one.emailAddresses.map { Labeled(label: Self.word($0.label), value: $0.value as String) },
                addresses: one.postalAddresses.map { Labeled(label: Self.word($0.label), value: CNPostalAddressFormatter.string(from: $0.value, style: .mailingAddress).replacingOccurrences(of: "\n", with: ", ")) })
        }
        return Found(people: Array(people), more: found.count > 10)
    }

    private static func word(_ label: String?) -> String? { label.map { CNLabeledValue<NSString>.localizedString(forLabel: $0) } }
}
