import ApplicationServices
import WebKit
import XCTest

/// What can be checked without the person's calendars or their permission.
final class CalendarTests: XCTestCase {
    func testTheToolsAreValidDefinitions() throws {
        let expected = [
            (CalendarCapability.definitions, ["list_calendars", "list_events", "create_event", "update_event", "delete_event"]),
            (RemindersCapability.definitions, ["list_lists", "list_reminders", "create_reminder", "update_reminder", "delete_reminder"]),
            (ShortcutsCapability.definitions, ["list_shortcuts", "run_shortcut"]),
            (ChromeCapability.definitions, ["list_tabs", "open_page", "read_page", "click", "fill", "choose", "close_tab"]),
            (InterfaceCapability.definitions, ["screen", "click", "type"]),
            (NotesCapability.definitions, ["find_notes", "read_note", "create_note", "add_to_note"]),
        ]
        for (definitions, names) in expected {
            let tools = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(definitions.utf8)) as? [[String: Any]])
            XCTAssertEqual(tools.compactMap { $0["name"] as? String }, names)
            for tool in tools {
                XCTAssertNotNil((tool["inputSchema"] as? [String: Any])?["type"])
                XCTAssertNotNil((tool["annotations"] as? [String: Any])?["readOnlyHint"])
            }
        }
    }

    func testATimeGivenCanBeGivenBack() throws {
        let text = String(decoding: try Wire.encoder.encode([Date(timeIntervalSince1970: 1_798_142_400)]), as: UTF8.self)
        XCTAssertNotNil(text.firstMatch(of: /T\d\d:\d\d:\d\d(Z|[+-]\d\d:\d\d)"/), text)
        XCTAssertEqual(try Wire.decoder.decode([Date].self, from: Data(text.utf8)), [Date(timeIntervalSince1970: 1_798_142_400)])
    }

    func testShortcutsAreRunOnlyOnceAllowedAndByAKnownName() async throws {
        let shortcuts = ShortcutsCapability()
        shortcuts.forbid()
        XCTAssertThrowsError(try shortcuts.tools())
        do { _ = try await shortcuts.call(tool: "list_shortcuts", arguments: "{}"); XCTFail("ran without being allowed") } catch {}
        _ = await shortcuts.ask()
        defer { shortcuts.forbid() }
        XCTAssertNoThrow(try shortcuts.tools())
        let names = try JSONDecoder().decode([String].self, from: Data(try await shortcuts.call(tool: "list_shortcuts", arguments: "{}").utf8))
        XCTAssertFalse(names.contains("--help"))
        do {
            _ = try await shortcuts.call(tool: "run_shortcut", arguments: #"{"name":"--help"}"#)
            XCTFail("an option was taken for a name")
        } catch CapabilityError.Failed(let reason) { XCTAssertEqual(reason, "no shortcut named --help") }
    }

    func testTheEndOfACommandIsNeverMissed() async throws {
        try await withThrowingTaskGroup(of: String.self) { group in
            for n in 0..<300 { group.addTask { try await Command.output(of: "/bin/echo", ["\(n)"], within: .seconds(30)) } }
            var count = 0
            for try await _ in group { count += 1 }
            XCTAssertEqual(count, 300)
        }
    }

    func testStoppingACallEndsItsCommand() async throws {
        let began = Date()
        let running = Task { try await Command.output(of: "/bin/sleep", ["30"], within: .seconds(60)) }
        try await Task.sleep(for: .milliseconds(300))
        running.cancel()
        do { _ = try await running.value; XCTFail("it finished") } catch {}
        XCTAssertLessThan(Date().timeIntervalSince(began), 5)
    }

    func testArgumentsAreReadAsTheSchemaNamesThem() throws {
        let change = try Wire.decoder.decode(EventChange.self, from: Data(#"{"title":"Lunch","start":"2026-12-24T12:00:00-08:00","end":"2026-12-24T21:00:00.500Z","all_day":true}"#.utf8))
        XCTAssertEqual(change.title, "Lunch")
        XCTAssertEqual(change.start, Date(timeIntervalSince1970: 1_798_142_400))
        XCTAssertEqual(change.allDay, true)
        XCTAssertNil(change.location)
    }

    func testWhatIsWrongIsSaidInWords() {
        func problem(_ json: String) -> String {
            do { _ = try Wire.decoder.decode(EventQuery.self, from: Data(json.utf8)); return "none" }
            catch let error as DecodingError { return Wire.explain(error) } catch { return "\(error)" }
        }
        XCTAssertEqual(problem(#"{"start":"2026-12-24T12:00:00Z"}"#), "end is required")
        XCTAssertEqual(problem(#"{"start":"tomorrow","end":"2026-12-24T12:00:00Z"}"#), "start: tomorrow is not a time like 2026-01-31T09:00:00-08:00")
        XCTAssertEqual(problem(#"{"start":5,"end":"2026-12-24T12:00:00Z"}"#), "start has the wrong type")
    }

    func testARangeMustBeOneTheCalendarAnswersWhole() {
        let now = Date()
        XCTAssertNoThrow(try EventQuery(start: now, end: now.addingTimeInterval(86400)).check())
        XCTAssertThrowsError(try EventQuery(start: now, end: now).check())
        XCTAssertThrowsError(try EventQuery(start: now, end: now.addingTimeInterval(2 * 366 * 86400)).check())
    }
}

final class DeviceTests: XCTestCase {
    func testAMacsNameBecomesOneTowerTakes() {
        for (name, expected) in ["Ana’s MacBook Air": "anas-macbook-air", "José's  Mac (2)": "joses-mac-2", "工作": "mac", "": "mac", String(repeating: "a-", count: 40): String(repeating: "a-", count: 19) + "a"] {
            XCTAssertEqual(DeviceName.made(from: name) ?? "mac", expected)
            XCTAssertTrue(DeviceName.usable(expected))
        }
    }

    func testOnlyAWebAddressIsDialed() {
        XCTAssertTrue(Device.usable(tower: " https://hub.example.com "))
        XCTAssertTrue(Device.usable(tower: "http://tower:8100"))
        for wrong in ["", "tower:8100", "ftp://tower", "file:///x", "http://"] { XCTAssertFalse(Device.usable(tower: wrong), wrong) }
        XCTAssertTrue(DeviceName.usable("my-mac-2"))
        for wrong in ["", "My Mac", "a--b", "-a"] { XCTAssertFalse(DeviceName.usable(wrong), wrong) }
    }
}

final class ChromeTests: XCTestCase {
    @MainActor
    func testControlsBelongToTheObservedPage() async throws {
        let web = WKWebView(frame: CGRect(x: 0, y: 0, width: 640, height: 480))
        web.loadHTMLString("<input><input type=password><button>Save</button><button disabled>Send</button>", baseURL: URL(string: "https://example.com/"))
        for _ in 0..<100 where web.isLoading { try await Task.sleep(for: .milliseconds(20)) }
        let result = try await web.evaluateJavaScript("""
        (() => {
          \(ChromeCapability.interact)
          const field = document.querySelector("input"), button = document.querySelector("button");
          let clicks = 0, changes = 0;
          button.onclick = () => clicks++;
          field.oninput = () => changes++;
          const {controls} = interact("read", "1", "a");
          if (controls.length !== 2 || controls[1].label !== "Save") return "listing";
          if (!interact("click","2","a.2").error || !interact("fill","1","a.2","x").error) return "wrong target";
          interact("fill","1","a.1","hello");
          if (field.value !== "hello" || changes !== 1) return "fill";
          button.textContent = "Delete";
          if (!interact("click","1","a.2").error) return "changed";
          interact("read","1","b");
          interact("click","1","b.2");
          interact("click","1","b.2");
          field.replaceWith(field.cloneNode());
          if (!interact("fill","1","b.1","x").error) return "replaced";
          return clicks === 1 ? "ok" : "click";
        })()
        """)
        XCTAssertEqual(result as? String, "ok")
    }

    /// The kinds of control real forms are made of, on a real page.
    @MainActor
    func testFormsCanBeFilledIn() async throws {
        let web = WKWebView(frame: CGRect(x: 0, y: 0, width: 640, height: 480))
        web.loadHTMLString("""
        <label>App type <select id=s required><option>Select Option<option>Driving Task<option disabled>Audio</select></label>
        <label>Day <input id=d type=date></label><label>Agree <input id=c type=checkbox></label>
        <div id=t role=tab aria-selected=false>Details</div><div id=r contenteditable aria-label=Body><p>old</p></div>
        <form id=f><input id=q aria-label=Search value=before></form><button id=m>Menu</button><div id=h></div>
        <iframe id=i srcdoc="<input aria-label=Inside><select aria-label=Size><option>S<option>L</select>"></iframe><input type=password aria-label=Secret>
        """, baseURL: URL(string: "https://example.com/"))
        for _ in 0..<100 where web.isLoading { try await Task.sleep(for: .milliseconds(20)) }
        let result = try await web.evaluateJavaScript("""
        (() => {
          \(ChromeCapability.interact)
          const by = id => document.getElementById(id);
          by("h").attachShadow({mode: "open"}).innerHTML = "<button>In a component</button>";
          let turn = 0, listed;
          const read = find => listed = interact("read", "1", "k" + turn++, find).controls;
          const use = (what, label, ...rest) => { read(); const c = listed.find(c => c.label === label); return c ? interact(what, "1", c.id, ...rest) : {error: "not listed: " + label}; };
          const seen = label => read().find(c => c.label === label);
          const wrong = [];
          const check = (what, right) => { if (!right) wrong.push(what); };
          const type = read().find(c => c.options?.includes("Driving Task"));
          check("options", type?.action === "choose" && type.label === "App type" && type.required && type.value === "Select Option" && !type.options.includes("Audio"));
          let changes = 0;
          by("s").onchange = () => changes++;
          check("no such option", interact("choose", "1", type.id, "Audio").error);
          check("choose", interact("choose", "1", type.id, "driving task").result && by("s").value === "Driving Task" && changes === 1);
          check("date", use("fill", "Day", "2026-01-31").result && by("d").value === "2026-01-31" && use("fill", "Day", "31 January").error);
          check("checkbox", use("click", "Agree").result && by("c").checked && seen("Agree").checked === true);
          by("t").onclick = () => by("t").setAttribute("aria-selected", "true");
          check("tab", seen("Details").checked === false && use("click", "Details").result && seen("Details").checked === true);
          check("editor", seen("Body").value === "old" && use("fill", "Body", "new text").result && by("r").innerText.trim() === "new text");
          let sent = 0;
          by("f").onsubmit = e => { e.preventDefault(); sent++; };
          check("fill alone", seen("Search").value === "before" && use("fill", "Search", "a").result && sent === 0);
          check("return", use("fill", "Search", "b", true).result && sent === 1);
          let opened = 0;
          by("m").onpointerdown = () => opened++;
          check("menu", use("click", "Menu").result && opened === 1);
          check("component", use("click", "In a component").result);
          check("frame", use("fill", "Inside", "x").result && by("i").contentDocument.querySelector("input").value === "x" && use("choose", "Size", "L").result);
          check("find", read("body").length === 1);
          check("password", !seen("Secret"));
          return wrong.join(", ") || "ok";
        })()
        """)
        XCTAssertEqual(result as? String, "ok")
        // As Chrome is given it: the function's own source, called.
        web.loadHTMLString("Outside<iframe srcdoc='Inside'></iframe>", baseURL: URL(string: "https://example.com/"))
        for _ in 0..<100 where web.isLoading { try await Task.sleep(for: .milliseconds(20)) }
        let text = try await web.evaluateJavaScript("(\(ChromeCapability.pageText))()")
        XCTAssertEqual(text as? String, "Outside\n\nInside")
    }

    func testOnlyWebPagesAreOpened() throws {
        XCTAssertEqual(try ChromeCapability.address("https://example.com/a?b=c"), "https://example.com/a?b=c")
        for bad in [nil, "", "example.com", "file:///etc/passwd", "javascript:alert(1)", "chrome://settings", "https://"] {
            XCTAssertThrowsError(try ChromeCapability.address(bad), bad ?? "none")
        }
    }

    func testALongTextComesInParts() {
        XCTAssertEqual(Part(of: "abcdefg", from: 0, limit: 3).text, "abc")
        XCTAssertEqual(Part(of: "abcdefg", from: 0, limit: 3).next, 3)
        XCTAssertEqual(Part(of: "abcdefg", from: 6, limit: 3).text, "g")
        XCTAssertNil(Part(of: "abcdefg", from: 4, limit: 3).next, "it ends exactly there")
        XCTAssertEqual(Part(of: "abcdefg", from: 99, limit: 3).text, "")
    }

    func testWhatChromeSaysIsPutInWords() {
        XCTAssertEqual(AppScript.explain("0:12: execution error: Error: Error: no tab 5 (-2700)", app: "Chrome"), "no tab 5")
        XCTAssertTrue(AppScript.explain("execution error: Error: Error: Not authorized to send Apple events to Notes. (-1743)", app: "Notes").contains("Automation"))
    }

    /// Checked without asking Chrome for anything: that would need the person's permission.
    func testTheScriptsAreValid() async throws {
        let compiled = FileManager.default.temporaryDirectory.appending(path: "\(UUID().uuidString).scpt")
        defer { try? FileManager.default.removeItem(at: compiled) }
        for script in [ChromeCapability.script, NotesCapability.script] {
            _ = try await Command.output(of: "/usr/bin/osacompile", ["-l", "JavaScript", "-o", compiled.path, "-e", script], within: .seconds(20))
        }
    }
}

final class NotesTests: XCTestCase {
    func testTextIsNeverMarkup() {
        XCTAssertEqual(NotesCapability.html("Milk & <b>eggs</b>\n\nBread"), "<div>Milk &amp; &lt;b&gt;eggs&lt;/b&gt;</div><div><br></div><div>Bread</div>")
        XCTAssertEqual(NotesCapability.html(""), "")
    }
}

/// What can be checked without the permission to use other apps.
final class InterfaceTests: XCTestCase {
    private func control(_ role: String, _ name: String = "", value: String? = nil, enabled: Bool = true, secure: Bool = false) -> Control {
        Control(element: AXUIElementCreateSystemWide(), role: role, name: name, value: value, enabled: enabled, secure: secure)
    }

    func testAControlIsOneLine() {
        XCTAssertEqual(control("AXButton", "New Note").line, #"button "New Note""#)
        XCTAssertEqual(control("AXPopUpButton", "Size", value: "12").line, #"pop up button "Size" = "12""#)
        XCTAssertEqual(control("AXCheckBox", "Wrap", value: "1", enabled: false).line, #"check box "Wrap" (on) (disabled)"#)
        XCTAssertEqual(control("AXTextArea", value: "Milk").line, #"text area = "Milk""#)
    }

    func testANumberMeansWhatItMeantWhenListed() {
        var lists = Lists()
        let window = WindowContext(AXUIElementCreateSystemWide())
        let first = lists.keep("a", [control("AXButton", "One"), control("AXButton", "Two")], window)
        _ = lists.keep("b", [control("AXButton", "Three")], WindowContext(nil))
        XCTAssertTrue(lists.find("\(first).2")?.2.window.map { CFEqual($0, window.window) } ?? false, "a number keeps the window it was read from")
        XCTAssertEqual(lists.find("\(first).2")?.1.name, "Two")
        XCTAssertEqual(lists.find("\(first).2")?.0, "a")
        for bad in ["\(first).0", "\(first).3", "99.1", "2", "a.b", "1.", ""] { XCTAssertNil(lists.find(bad), bad) }
        for _ in 0..<8 { _ = lists.keep("c", [], WindowContext(nil)) }
        XCTAssertNil(lists.find("\(first).2"), "an old list is forgotten")
    }

    func testAChangedControlIsNotTheSame() {
        let told = control("AXButton", "Save")
        XCTAssertTrue(told.isStill(control("AXButton", "Save", value: "1")))
        XCTAssertFalse(told.isStill(control("AXButton", "Delete")))
        XCTAssertFalse(told.isStill(nil))
        let field = control("AXTextArea", value: "alpha")
        XCTAssertTrue(field.isStill(control("AXTextArea", value: "alpha")))
        XCTAssertFalse(field.isStill(control("AXTextArea", value: "bravo")), "the field now shows another note")
    }

    func testOnlyAddedAppsAreUsedAndNeverThePasswordOnes() async {
        let kept = InterfaceCapability.apps
        defer { InterfaceCapability.apps = kept }
        InterfaceCapability.apps = ["com.apple.Notes", "com.apple.Passwords", "org.nighthawklabs.waypoint"]
        XCTAssertEqual(InterfaceCapability.apps, ["com.apple.Notes"])
        for app in ["TextEdit", "Passwords", "Waypoint"] {
            do { _ = try await InterfaceCapability().run("screen", Data(#"{"app":"\#(app)"}"#.utf8)); XCTFail("\(app) was used") } catch {}
        }
    }
}

final class RecordsTests: XCTestCase {
    func testAnAgentIsNamedByTheReadablePartOfItsId() {
        XCTAssertEqual(Agent.name(of: "https://hub.example/oauth/some-app-client.json"), "some-app")
        XCTAssertEqual(Agent.name(of: "system:serviceaccount:space:worker"), "Your workspace")
        XCTAssertEqual(Agent.name(of: "client_123"), "client_123")
        XCTAssertEqual(Agent.name(of: "https://agent.example/oauth/public-client.json"), "agent.example")
        XCTAssertEqual(Agent.name(of: "https://agent.example/oauth/client-metadata"), "agent.example")
    }

    func testTheLogIsReadAsPilotWritesIt() throws {
        let json = #"{"id":7,"at":"2026-12-23T20:41:18.645Z","connection":"calendar","tool":"list_events","caller":"user_a","agent":null,"ok":false,"denied":true,"error":null}"#
        let call = try Wire.decoder.decode(Call.self, from: Data(json.utf8))
        XCTAssertEqual(call.outcome, .denied)
        XCTAssertEqual(call.by, "You")
    }
}
