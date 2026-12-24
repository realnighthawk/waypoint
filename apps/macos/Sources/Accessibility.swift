import AppKit
import ApplicationServices

/// One button, field or text of an app, as macOS describes it to assistive apps. Reading or using one never moves the pointer.
struct Control: @unchecked Sendable {
    // An AXUIElement is only a reference, safe to use from any thread; it is not marked so.
    let element: AXUIElement
    let role: String
    let name: String
    /// What a field holds, or whether a switch is on. Never read from a password field.
    let value: String?
    let enabled: Bool
    let secure: Bool

    static let fields: Set<String> = ["AXTextField", "AXTextArea", "AXSearchField", "AXComboBox"]
    static let pressed: Set<String> = [
        "AXButton", "AXCheckBox", "AXRadioButton", "AXMenuItem", "AXMenuButton", "AXPopUpButton", "AXLink", "AXDisclosureTriangle", "AXTab", "AXSwitch",
    ]
    static let rows: Set<String> = ["AXRow", "AXOutlineRow"]
    private static let switches: Set<String> = ["AXCheckBox", "AXRadioButton", "AXSwitch", "AXDisclosureTriangle"]

    var isField: Bool { Self.fields.contains(role) }
    var isRow: Bool { Self.rows.contains(role) }

    /// One line for an agent: `button "New Note"`, `text area = "Milk"`, `check box "Wrap lines" (on)`.
    var line: String {
        var said = secure ? "password field, not to be used" : Self.kind(role)
        if !name.isEmpty { said += " \"\(name)\"" }
        if let value { said += Self.switches.contains(role) ? (value == "0" ? " (off)" : " (on)") : " = \"\(value)\"" }
        return enabled ? said : said + " (disabled)"
    }

    /// `AXPopUpButton` is `pop up button`.
    static func kind(_ role: String) -> String {
        role.dropFirst(role.hasPrefix("AX") ? 2 : 0).replacing(/([a-z])([A-Z])/) { "\($0.1) \($0.2)" }.lowercased()
    }

    /// The same control still: what an agent was told of is what it acts on. A field must hold what it held too: apps reuse one field for
    /// another document (Notes, for each note), and only what it holds tells them apart. A switch's value may change.
    func isStill(_ now: Control?) -> Bool {
        now.map { $0.role == role && $0.name == name && $0.secure == secure && (!isField || $0.value == value) } ?? false
    }
}

/// macOS's Accessibility, as far as Waypoint uses it.
enum Accessibility {
    static var allowed: Bool { AXIsProcessTrusted() }
    /// Shows macOS's own question, and lists the app in System Settings.
    static func ask() -> Bool { AXIsProcessTrustedWithOptions(["AXTrustedCheckOptionPrompt": true] as CFDictionary) }

    static func app(_ pid: pid_t) -> AXUIElement {
        // For every element: an app that hangs is given up on.
        AXUIElementSetMessagingTimeout(AXUIElementCreateSystemWide(), 1.5)
        return AXUIElementCreateApplication(pid)
    }

    static func get(_ element: AXUIElement, _ attribute: String) -> CFTypeRef? {
        var value: CFTypeRef?
        return AXUIElementCopyAttributeValue(element, attribute as CFString, &value) == .success ? value : nil
    }

    static func element(_ element: AXUIElement, _ attribute: String) -> AXUIElement? {
        guard let found = get(element, attribute), CFGetTypeID(found) == AXUIElementGetTypeID() else { return nil }
        return (found as! AXUIElement)
    }

    static func elements(_ element: AXUIElement, _ attribute: String) -> [AXUIElement] { get(element, attribute) as? [AXUIElement] ?? [] }

    static func set(_ element: AXUIElement, _ attribute: String, _ value: CFTypeRef) -> Bool {
        AXUIElementSetAttributeValue(element, attribute as CFString, value) == .success
    }

    static func can(_ element: AXUIElement, _ action: String) -> Bool {
        var names: CFArray?
        return AXUIElementCopyActionNames(element, &names) == .success && (names as? [String] ?? []).contains(action)
    }

    /// An app that opens a dialog may answer only once it is closed, so no answer in time is not a failure.
    static func perform(_ element: AXUIElement, _ action: String) -> Bool {
        [.success, .cannotComplete].contains(AXUIElementPerformAction(element, action as CFString))
    }

    /// The control and what is in it, or nil if it is gone.
    static func read(_ element: AXUIElement) -> (control: Control, children: [AXUIElement])? {
        let wanted = ["AXRole", "AXSubrole", "AXTitle", "AXDescription", "AXEnabled", "AXPlaceholderValue", "AXHelp", "AXChildren"]
        var values: CFArray?
        // All at once: each question is a trip to the other app.
        guard AXUIElementCopyMultipleAttributeValues(element, wanted as CFArray, [], &values) == .success,
              let found = values as? [AnyObject], found.count == wanted.count, let role = found[0] as? String else { return nil }
        let texts = [2, 3, 5, 6].map { (found[$0] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
        let secure = role == "AXSecureTextField" || found[1] as? String == "AXSecureTextField"
        let held = secure || !(role == "AXStaticText" || Control.fields.contains(role) || Control.pressed.contains(role)) ? nil : text(get(element, "AXValue"))
        var name = texts.first { !$0.isEmpty } ?? ""
        if role == "AXStaticText", let held, !held.isEmpty { name = held }
        let control = Control(element: element, role: role, name: clipped(name, 300), value: role == "AXStaticText" ? nil : held.map { clipped($0, 4000) },
                              enabled: found[4] as? Bool ?? true, secure: secure)
        return (control, found[7] as? [AXUIElement] ?? [])
    }

    static func text(_ value: CFTypeRef?) -> String? { value as? String ?? (value as? NSNumber)?.stringValue }

    static func clipped(_ text: String, _ limit: Int) -> String { text.count > limit ? text.prefix(limit) + "…" : text }
}
