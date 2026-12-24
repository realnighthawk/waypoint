import AppKit
import ApplicationServices
import os

/// Using an app the way a person does, for apps that offer nothing better: what its window shows as a numbered list, pressing one, typing into
/// one. Only in the apps the person added. The pointer stays where it is, and nothing comes to the front.
final class InterfaceCapability: OnDevice, @unchecked Sendable {
    static let connection = "interface"
    private static let setting = "interface-apps"
    static let listed = 200
    private static let visited = 5000

    /// Never, even if added: Waypoint would let an agent undo the person's stop, and the others hold their passwords.
    static let never: Set<String> = [
        "org.nighthawklabs.waypoint", "com.apple.Passwords", "com.apple.keychainaccess", "com.apple.SecurityAgent", "com.1password.1password",
        "com.agilebits.onepassword7", "com.bitwarden.desktop", "org.keepassxc.keepassxc", "com.dashlane.Dashlane", "com.lastpass.LastPass", "me.proton.pass.electron",
    ]

    /// The apps the person added, by bundle id.
    static var apps: [String] {
        get { (UserDefaults.standard.stringArray(forKey: setting) ?? []).filter { !never.contains($0) } }
        set { UserDefaults.standard.set(newValue, forKey: setting) }
    }

    let name = InterfaceCapability.connection, title = "Interface", symbol = "macwindow.and.cursorarrow"
    let summary = "Read, press and type in the apps you add."
    let privacyPane: String? = "Privacy_Accessibility"
    var allowed: Bool { Accessibility.allowed }
    func ask() async -> Bool { Accessibility.ask() }

    private let lists = OSAllocatedUnfairLock(initialState: Lists())

    func run(_ tool: String, _ input: Data) async throws -> any Encodable {
        switch tool {
        case "screen":
            let wanted = try Wire.decoder.decode(ScreenRequest.self, from: input)
            guard let named = wanted.app else {
                return ["apps": Self.apps.compactMap { NSWorkspace.shared.urlForApplication(withBundleIdentifier: $0).map(Self.name(of:)) }]
            }
            return try await screen(try Self.added(named), menu: wanted.menu, find: wanted.find)
        case "click":
            let (app, control, context) = try listed(try Wire.decoder.decode(ClickRequest.self, from: input).id)
            try Task.checkCancellation()
            try press(control)
            return try await after(app, context, pressed: control)
        case "type":
            let wanted = try Wire.decoder.decode(TypeRequest.self, from: input)
            let (app, control, context) = try listed(wanted.id)
            guard control.isField else { throw failed("\(wanted.id) is not a field") }
            try await type(wanted.text, into: control, of: app, replace: wanted.replace ?? false)
            if wanted.enter == true {
                try Task.checkCancellation()
                try check(context, in: app)
                try enter(control, of: app)
            }
            return try await after(app, context, pressed: nil, submitted: wanted.enter == true)
        default: throw failed("no tool \(tool)")
        }
    }

    /// For the log: which app and which control. Never what is typed, nor what a row or a text says, which is the person's own.
    func about(tool: String, arguments: String) throws -> String? {
        let input = Data(arguments.utf8)
        if tool == "screen" { return try? Wire.decoder.decode(ScreenRequest.self, from: input).app }
        guard let id = try? Wire.decoder.decode(ClickRequest.self, from: input).id, let (app, control, _) = lists.withLock({ $0.find(id) }) else { return nil }
        let what = control.name.isEmpty || control.isRow || control.role == "AXStaticText" ? Control.kind(control.role) : Accessibility.clipped(control.name, 60)
        return "\(what) in \(Self.name(of: app))"
    }

    // MARK: Apps

    static func name(of app: URL) -> String { app.deletingPathExtension().lastPathComponent }
    private static func name(of bundle: String) -> String { NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundle).map(name(of:)) ?? bundle }

    private static func added(_ named: String) throws -> String {
        guard let app = apps.first(where: { $0.caseInsensitiveCompare(named) == .orderedSame || name(of: $0).caseInsensitiveCompare(named) == .orderedSame }) else {
            throw failed("\(named) is not one of the apps this can use")
        }
        return app
    }

    /// The app, opened behind the others if it is closed or has no window.
    private func open(_ app: String) async throws -> AXUIElement {
        if let element = Self.running(app), !Self.windows(element).isEmpty { return element }
        guard let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: app) else { throw failed("that app is not on this Mac any more") }
        let quietly = NSWorkspace.OpenConfiguration()
        quietly.activates = false
        _ = try await NSWorkspace.shared.openApplication(at: url, configuration: quietly)
        for _ in 0..<40 {
            if let element = Self.running(app), !Self.windows(element).isEmpty { return element }
            try await Task.sleep(for: .milliseconds(250))
        }
        throw failed("\(Self.name(of: app)) shows no window")
    }

    private static func running(_ app: String) -> AXUIElement? {
        NSRunningApplication.runningApplications(withBundleIdentifier: app).first { !$0.isTerminated }.map { Accessibility.app($0.processIdentifier) }
    }

    /// The window in use first. Some apps answer only for that one.
    private static func windows(_ app: AXUIElement) -> [AXUIElement] {
        var found = ["AXFocusedWindow", "AXMainWindow"].compactMap { Accessibility.element(app, $0) }
        found += Accessibility.elements(app, "AXWindows")
        return found.reduce(into: []) { all, one in if !all.contains(where: { CFEqual($0, one) }) { all.append(one) } }
    }

    // MARK: Reading

    private func screen(_ app: String, menu: String?, find: String?) async throws -> Screen {
        try await show(app, try await open(app), menu: menu, find: find)
    }

    private func show(_ app: String, _ element: AXUIElement, menu: String?, find: String?) async throws -> Screen {
        // Apps built on Chromium describe their pages only once asked to.
        if Accessibility.get(element, "AXManualAccessibility") as? Bool == false, Accessibility.set(element, "AXManualAccessibility", kCFBooleanTrue) {
            try await Task.sleep(for: .seconds(1))
        }
        let menus = Self.menus(element)
        let window = Self.windows(element).first
        let context = WindowContext(window)
        let roots: [AXUIElement]
        if let menu {
            guard let chosen = menus.first(where: { $0.title.caseInsensitiveCompare(menu) == .orderedSame }) else { throw failed("no menu named \(menu)") }
            roots = [chosen.element]
        } else {
            // A menu the app has open is on top of its window.
            roots = Accessibility.elements(element, "AXChildren").filter { Accessibility.get($0, "AXRole") as? String == "AXMenu" } + [window].compactMap(\.self)
        }
        let (controls, more) = try Self.walk(roots, find: find)
        let list = lists.withLock { $0.keep(app, controls, context) }
        return Screen(app: Self.name(of: app), window: context.title, menus: menus.map(\.title),
                      controls: controls.enumerated().map { "\(list).\($0.offset + 1) \($0.element.line)" }, more: more ? true : nil)
    }

    /// The menu bar's menus, without the Apple menu, which is the Mac's and not the app's.
    private static func menus(_ app: AXUIElement) -> [(title: String, element: AXUIElement)] {
        guard let bar = Accessibility.element(app, "AXMenuBar") else { return [] }
        return Accessibility.elements(bar, "AXChildren").dropFirst().map { (Accessibility.get($0, "AXTitle") as? String ?? "", $0) }.filter { !$0.0.isEmpty }
    }

    /// What there is to read, press and fill in, in the order the app gives it.
    private static func walk(_ roots: [AXUIElement], find: String?) throws -> ([Control], more: Bool) {
        var found: [Control] = [], seen = 0, last = ""
        // With whether it is inside a row, whose texts are the row's name already.
        var next: [(AXUIElement, Bool)] = roots.reversed().map { ($0, false) }
        while let (element, inRow) = next.popLast() {
            seen += 1
            if seen > visited || found.count >= listed { return (found, true) }
            if seen.isMultiple(of: 50) { try Task.checkCancellation() }
            guard let (read, children) = Accessibility.read(element) else { continue }
            var control = read
            if control.isRow { control = control.named(texts(children)) }
            let isMenu = control.role == "AXMenuItem" && !children.isEmpty // opens another menu: only what is in that can be chosen
            let worth = control.role == "AXStaticText" ? !inRow && !control.name.isEmpty && control.name != last
                : control.isField || control.secure || control.isRow || Control.pressed.contains(control.role) && !isMenu && !(control.name.isEmpty && control.role == "AXMenuItem")
            if worth, find.map({ control.line.localizedCaseInsensitiveContains($0) }) ?? true {
                found.append(control)
                last = control.name
            }
            if !control.isField, !control.secure { next += children.reversed().map { ($0, inRow || control.isRow) } }
        }
        return (found, false)
    }

    /// The texts in a row, as its name.
    private static func texts(_ roots: [AXUIElement]) -> String {
        var found: [String] = [], next = Array(roots.reversed()), seen = 0
        while let element = next.popLast(), seen < 60, found.count < 8 {
            seen += 1
            guard let (control, children) = Accessibility.read(element), !control.secure else { continue }
            if control.role == "AXStaticText" || control.isField, let text = control.role == "AXStaticText" ? control.name : control.value, !text.isEmpty { found.append(text) }
            next += children.reversed()
        }
        return Accessibility.clipped(found.joined(separator: ", "), 300)
    }

    // MARK: Acting

    /// The control an agent means, if it is still what the agent was told, in an app it may still use.
    private func check(_ context: WindowContext, in app: String) throws {
        guard Self.apps.contains(app) else { throw failed("\(Self.name(of: app)) is not one of the apps this can use") }
        guard Self.running(app) != nil, context.isStill else {
            throw failed("the window or document changed; ask for the screen again")
        }
    }

    private func listed(_ id: String) throws -> (String, Control, WindowContext) {
        guard let (app, told, context) = lists.withLock({ $0.find(id) }) else { throw failed("no control \(id); ask for the screen again") }
        try check(context, in: app)
        guard !told.secure else { throw failed("password fields are for the person only") }
        var now = Accessibility.read(told.element)
        if told.isRow, let (control, children) = now { now = (control.named(Self.texts(children)), children) }
        guard told.isStill(now?.control) else { throw failed("\(id) has changed or gone; ask for the screen again") }
        guard now?.control.enabled == true || told.role == "AXMenuItem" else { throw failed("\(id) is disabled") } // a closed menu's items are not kept up to date
        return (app, told, context)
    }

    private func press(_ control: Control) throws {
        if control.isField, Accessibility.set(control.element, "AXFocused", kCFBooleanTrue) { return }
        if control.isRow, Accessibility.set(control.element, "AXSelected", kCFBooleanTrue) { return }
        // What is pressed is often around what is read: the text of a link, say.
        var around: AXUIElement? = control.element
        for _ in 0..<4 {
            guard let element = around else { break }
            if Accessibility.can(element, "AXPress") {
                guard Accessibility.perform(element, "AXPress") else { throw failed("the app did not take the press") }
                return
            }
            around = Accessibility.element(element, "AXParent")
        }
        throw failed("that cannot be pressed")
    }

    private func type(_ text: String, into control: Control, of app: String, replace: Bool) async throws {
        let field = control.element
        func held() -> String { Accessibility.text(Accessibility.get(field, "AXValue")) ?? "" }
        let before = held()
        // An empty web field may hold only a line break.
        let expected = replace || before == "\n" ? text : before + text
        func took() async throws -> Bool {
            for _ in 0..<10 {
                if Self.same(held(), expected) { return true }
                try await Task.sleep(for: .milliseconds(50))
            }
            return false
        }
        _ = Accessibility.set(field, "AXFocused", kCFBooleanTrue)
        let length = before.utf16.count
        var range = replace ? CFRange(location: 0, length: length) : CFRange(location: length, length: 0)
        try Task.checkCancellation()
        // Put in as typing would, which keeps the rest and its formatting; then as a whole; then as keys.
        if let selection = AXValueCreate(.cfRange, &range), Accessibility.set(field, "AXSelectedTextRange", selection), Accessibility.set(field, "AXSelectedText", text as CFString),
           try await took() { return }
        guard held() == before else { throw failed("the field took something else than was typed; ask for the screen again") }
        try Task.checkCancellation()
        if Accessibility.set(field, "AXValue", expected as CFString), try await took() { return }
        guard held() == before else { throw failed("the field took something else than was typed; ask for the screen again") }
        try Task.checkCancellation()
        let pid = try focused(control, of: app)
        for part in stride(from: 0, to: text.utf16.count, by: 20) {
            let units = Array(text.utf16.dropFirst(part).prefix(20))
            for down in [true, false] {
                let key = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: down)
                key?.keyboardSetUnicodeString(stringLength: units.count, unicodeString: units)
                key?.postToPid(pid)
            }
        }
        guard try await took() else { throw failed("the field did not take the text as typed; ask for the screen to see what it holds") }
    }

    /// Some fields change quotes and spaces as they are typed.
    static func same(_ a: String, _ b: String) -> Bool {
        func plain(_ text: String) -> String {
            text.replacing(/[“”]/, with: "\"").replacing(/[‘’]/, with: "'").replacing("\u{a0}", with: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return plain(a) == plain(b)
    }

    private func enter(_ control: Control, of app: String) throws {
        if Accessibility.can(control.element, "AXConfirm"), Accessibility.perform(control.element, "AXConfirm") { return }
        let pid = try focused(control, of: app)
        for down in [true, false] { CGEvent(keyboardEventSource: nil, virtualKey: 36, keyDown: down)?.postToPid(pid) }
    }

    /// Keys go to whatever has the app's attention, so only once that is this field.
    private func focused(_ control: Control, of app: String) throws -> pid_t {
        var pid: pid_t = 0
        guard AXUIElementGetPid(control.element, &pid) == .success, let now = Accessibility.element(Accessibility.app(pid), "AXFocusedUIElement"), CFEqual(now, control.element) else {
            throw failed("\(Self.name(of: app)) did not go to that field")
        }
        return pid
    }

    /// Typing already checks the value. A press may change the control, open a window or close the app.
    private func after(_ app: String, _ context: WindowContext, pressed: Control?, submitted: Bool = false) async throws -> Screen {
        if pressed != nil || submitted {
            let deadline = ContinuousClock.now + .milliseconds(500)
            while ContinuousClock.now < deadline {
                try Task.checkCancellation()
                // Done waiting once the app closes, its window or document changes, or another window comes up front.
                guard let running = Self.running(app), context.isStill, let front = Self.windows(running).first, let window = context.window, CFEqual(front, window) else { break }
                if let pressed {
                    if pressed.isField, Accessibility.get(pressed.element, "AXFocused") as? Bool == true { break }
                    if pressed.isRow, Accessibility.get(pressed.element, "AXSelected") as? Bool == true { break }
                    guard let now = Accessibility.read(pressed.element)?.control,
                          now.role == pressed.role, now.value == pressed.value, now.enabled == pressed.enabled else { break }
                }
                try await Task.sleep(for: .milliseconds(50))
            }
        }
        guard let element = Self.running(app) else { return Screen(app: Self.name(of: app), window: nil, menus: [], controls: [], more: nil) }
        return try await show(app, element, menu: nil, find: nil)
    }
}

/// The window a list was read from, and the document it showed.
struct WindowContext: @unchecked Sendable {
    let window: AXUIElement?
    let title, document: String?

    init(_ window: AXUIElement?) {
        self.window = window
        title = window.flatMap { Accessibility.get($0, "AXTitle") as? String }
        document = window.flatMap { Accessibility.get($0, "AXDocument") as? String }
    }

    /// Still open, on the same document. Its title is not compared: it changes by itself (an edit mark, a page loading).
    var isStill: Bool {
        guard let window else { return true }
        return Accessibility.read(window) != nil && Accessibility.get(window, "AXDocument") as? String == document
    }
}

extension Control {
    func named(_ name: String) -> Control { Control(element: element, role: role, name: name.isEmpty ? self.name : name, value: value, enabled: enabled, secure: secure) }
}

/// The last few lists given out, so a number means the control it meant when the agent was told of it.
struct Lists {
    private var next = 1
    private var kept: [(number: Int, app: String, controls: [Control], context: WindowContext)] = []

    mutating func keep(_ app: String, _ controls: [Control], _ context: WindowContext) -> Int {
        defer { next += 1 }
        kept = kept.suffix(7) + [(next, app, controls, context)]
        return next
    }

    /// `3.12` is the twelfth control of the third list.
    func find(_ id: String) -> (String, Control, WindowContext)? {
        let parts = id.split(separator: ".", omittingEmptySubsequences: false).map { Int($0) }
        guard parts.count == 2, let number = parts[0], let at = parts[1], let list = kept.first(where: { $0.number == number }), list.controls.indices.contains(at - 1) else { return nil }
        return (list.app, list.controls[at - 1], list.context)
    }
}

struct ScreenRequest: Decodable { var app, menu, find: String? }
struct ClickRequest: Decodable { let id: String }
struct TypeRequest: Decodable { let id, text: String; var replace, enter: Bool? }

struct Screen: Encodable {
    let app: String
    let window: String?
    let menus, controls: [String]
    /// There was more than fits; `find` narrows it.
    let more: Bool?
}

extension InterfaceCapability {
    static let definitions = """
    [
      {"name":"screen","title":"See an app","description":"What an app's window shows, as a list of its texts, buttons and fields, each with an id to click or type into. Without app, the apps this can use. Use an app's own tools where it has them; this is for those that have none.",
       "inputSchema":{"type":"object","properties":{
         "app":{"type":"string","description":"The app's name. It is opened, behind the others, if it is closed."},
         "menu":{"type":"string","description":"List what is in this menu of its menu bar instead."},
         "find":{"type":"string","description":"Only what has this in it. For when there is more than fits."}}},
       "annotations":{"readOnlyHint":true,"openWorldHint":true}},
      {"name":"click","title":"Press a control","description":"Presses a button or link, chooses a menu's item, or selects a row, by its id. Refused if it has changed since it was listed. Gives what the app shows then.",
       "inputSchema":{"type":"object","required":["id"],"properties":{"id":{"type":"string","description":"As listed: 3.12"}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":true}},
      {"name":"type","title":"Type into a field","description":"Adds text at the end of a field, or replaces what it holds. Password fields are refused. Gives what the app shows then.",
       "inputSchema":{"type":"object","required":["id","text"],"properties":{
         "id":{"type":"string","description":"As listed: 3.12"},"text":{"type":"string"},
         "replace":{"type":"boolean","description":"In place of what it holds."},"enter":{"type":"boolean","description":"Press Return after, which sends or searches in many apps."}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":true}}
    ]
    """
}
