import Foundation

/// The person's Chrome, through its own scripting interface: its tabs, and the text of a page. The person's place is kept: nothing comes to the
/// front, and the tab they are on stays the one they are on. Incognito windows are left out of everything.
final class ChromeCapability: Forbiddable, @unchecked Sendable {
    private static let setting = "chrome-allowed"

    let name = "chrome", title = "Chrome", symbol = "globe"
    let summary = "Open and close tabs, read pages, click controls and fill text fields."
    let privacyPane: String? = "Privacy_Automation"
    /// macOS tells whether it allows this only while Chrome is open, so the person's yes is kept here; macOS still checks each call.
    var allowed: Bool { UserDefaults.standard.bool(forKey: Self.setting) }

    /// macOS asks the person the first time Chrome is spoken to, which opens it.
    func ask() async -> Bool {
        let yes = (try? await AppScript.run(Self.script, ["ask"], app: title, within: .seconds(120))) != nil
        UserDefaults.standard.set(yes, forKey: Self.setting)
        return yes
    }
    func forbid() { UserDefaults.standard.set(false, forKey: Self.setting) }

    func run(_ tool: String, _ input: Data) async throws -> any Encodable {
        let wanted = try Wire.decoder.decode(TabRequest.self, from: input)
        func id() throws -> String {
            guard let id = wanted.id else { throw failed("id is required") }
            return id
        }
        switch tool {
        case "list_tabs": return try await Self.answer([ChromeTab].self, ["list"])
        case "open_page": return try await Self.answer(ChromeTab.self, ["open", try Self.address(wanted.url)])
        case "read_page":
            let page = try await Self.answer(ChromePage.self, ["read", try id(), wanted.controls == true ? String(UUID().uuidString.prefix(8)) : ""])
            let part = Part(of: page.text, from: wanted.start ?? 0)
            return ChromePage(title: page.title, url: page.url, text: part.text, next: part.next, controls: page.controls)
        case "click", "fill":
            guard let element = wanted.element, !element.isEmpty else { throw failed("element is required") }
            var arguments = [tool, try id(), element]
            if tool == "fill" {
                guard let text = wanted.text else { throw failed("text is required") }
                arguments.append(text)
            }
            return try await Self.answer([String: String].self, arguments)
        case "close_tab": return try await Self.answer(ChromeTab.self, ["close", try id()])
        default: throw failed("no tool \(tool)")
        }
    }

    /// Only a web page: a `file:` address would read this Mac's files, and a `javascript:` one would act on the page.
    static func address(_ text: String?) throws -> String {
        guard let text else { throw failed("url is required") }
        guard let url = URL(string: text), ["http", "https"].contains(url.scheme?.lowercased()), url.host() != nil else { throw failed("url must be a whole http or https address") }
        return url.absoluteString
    }

    private static func answer<Answer: Decodable>(_ answer: Answer.Type, _ arguments: [String]) async throws -> Answer {
        try await AppScript.answer(answer, script, arguments, app: "Chrome", within: .seconds(30))
    }

    // Keep the observation on the node itself: replacing or navigating away from it invalidates its id.
    static let interact = #"""
    function interact(what, tab, key, text) {
      const stale = {error: "The control changed or is gone; read the page with controls again."};
      if (!/^https?:$/.test(location.protocol)) return stale;
      const controls = [], slot = Symbol.for("waypoint.control");
      for (const node of document.querySelectorAll("a[href],button,input,textarea,[role=button]")) {
        if (node.matches(":disabled") || node.closest('[inert],[aria-disabled="true"],[aria-hidden="true"]') ||
            !node.getClientRects().length || getComputedStyle(node).visibility !== "visible") continue;
        const input = node.tagName === "INPUT", link = node.tagName === "A";
        const field = node.tagName === "TEXTAREA" || (input && ["text","search","email","url","tel"].includes(node.type));
        if (field && node.readOnly || input && !field && !["button","submit","checkbox","radio"].includes(node.type)) continue;
        if (link && !/^https?:$/.test(node.protocol)) continue;
        const action = field ? "fill" : "click";
        const label = (node.getAttribute("aria-label") || node.labels?.[0]?.innerText || node.innerText ||
          node.placeholder || node.title || (input && ["button","submit"].includes(node.type) && node.value) || node.name || "").trim();
        const signature = JSON.stringify([tab, location.href, node.type, node.name, label, node.href, node.form?.action, node.checked, action]);
        if (what === "read") {
          const id = key + "." + (controls.length + 1);
          node[slot] = {id, signature};
          controls.push({id, action, label: label.slice(0, 200)});
          if (controls.length === 200) break;
        } else if (node[slot]?.id === key) {
          if (node[slot].signature !== signature || what !== action) return stale;
          delete node[slot];
          if (field) {
            const proto = input ? HTMLInputElement.prototype : HTMLTextAreaElement.prototype;
            Object.getOwnPropertyDescriptor(proto, "value").set.call(node, text);
            node.dispatchEvent(new Event("input", {bubbles:true}));
            node.dispatchEvent(new Event("change", {bubbles:true}));
            if (node.value !== text) return {error:"The field did not keep the text; read the page again."};
            return {result:"filled"};
          }
          node.click();
          return {result:"click dispatched"};
        }
      }
      return what === "read" ? {controls} : stale;
    }
    """#

    static let script = """
    \(interact)
    function run([what, given, key, textToFill]) {
      const chrome = Application("Google Chrome");
      if (what === "ask") { chrome.windows.length; return "yes"; }
      const running = chrome.running();
      if (!running && what === "list") return "[]";
      const windows = () => chrome.windows().filter(w => w.mode() !== "incognito");
      const told = (tab, active) => ({ id: String(tab.id()), title: tab.title() || "", url: tab.url() || "", active });
      const find = id => {
        for (const w of windows()) {
          const at = w.tabs.id().map(String).indexOf(id);
          if (at >= 0) return { window: w, at, tab: w.tabs[at] };
        }
        throw new Error("no tab " + id);
      };
      if (what === "list") {
        return JSON.stringify(windows().flatMap(w => {
          const active = w.activeTabIndex() - 1;
          const [ids, titles, urls] = [w.tabs.id(), w.tabs.title(), w.tabs.url()];
          return ids.map((id, i) => ({ id: String(id), title: titles[i] || "", url: urls[i] || "", active: i === active }));
        }));
      }
      if (what === "open") {
        let w = windows()[0], tab;
        if (w) {
          const was = w.activeTabIndex();
          w.tabs.push(chrome.Tab({ url: given }));
          tab = w.tabs[w.tabs.length - 1];
          const id = String(tab.id());
          w.activeTabIndex = was;
          tab = find(id).tab;
        } else {
          w = chrome.Window().make();
          tab = w.tabs[0];
          tab.url = given;
        }
        for (let i = 0; i < 40 && tab.loading(); i++) delay(0.25);
        return JSON.stringify(told(tab, w.activeTab.id() === tab.id()));
      }
      const { window: w, at, tab } = find(given);
      function interactWithPage() {
        if (!/^https?:\\/\\//i.test(tab.url())) throw new Error("Choose an http or https tab");
        const args = JSON.stringify([what, given, key, textToFill]);
        const result = JSON.parse(tab.execute({javascript: "JSON.stringify((" + interact.toString() + ")(..." + args + "))"}));
        if (!result || result.error) throw new Error(result && result.error || "Read the page again before retrying");
        return result;
      }
      if (what === "click" || what === "fill") return JSON.stringify(interactWithPage());
      if (what === "read") {
        for (let i = 0; i < 40 && tab.loading(); i++) delay(0.25);
        const text = tab.execute({ javascript: "document.body ? document.body.innerText : ''" });
        const controls = key ? interactWithPage().controls : undefined;
        return JSON.stringify({ title: tab.title() || "", url: tab.url() || "", text: text || "", controls });
      }
      if (what !== "close") throw new Error("Unknown tab operation");
      const closing = told(tab, w.activeTabIndex() - 1 === at);
      tab.close();
      return JSON.stringify(closing);
    }
    """
}

struct TabRequest: Decodable { var id, url, element, text: String?; var start: Int?; var controls: Bool? }

struct ChromeTab: Codable { let id, title, url: String; let active: Bool }

struct ChromePage: Codable {
    let title, url, text: String
    /// Where to read on from, when there is more.
    var next: Int?
    struct Control: Codable { let id, action, label: String }
    var controls: [Control]?
}

extension ChromeCapability {
    static let definitions = """
    [
      {"name":"list_tabs","title":"List tabs","description":"The tabs open in the person's Chrome, with their ids. active is the one showing in its window. Incognito windows are left out.",
       "inputSchema":{"type":"object","properties":{}},"annotations":{"readOnlyHint":true}},
      {"name":"open_page","title":"Open a page","description":"Opens a web page in a new tab, signed in as the person is, without moving them from the tab they are on. Waits for it to load, and gives the tab's id.",
       "inputSchema":{"type":"object","required":["url"],"properties":{"url":{"type":"string","format":"uri","description":"A whole http or https address."}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":true}},
      {"name":"read_page","title":"Read a page","description":"The text of a tab's page. A long page comes in parts: when next is given, ask again with it as start. Set controls to true for up to 200 clickable controls and editable text fields on a web page.",
       "inputSchema":{"type":"object","required":["id"],"properties":{"id":{"type":"string","description":"The tab's id."},"start":{"type":"integer","minimum":0},"controls":{"type":"boolean"}}},
       "annotations":{"readOnlyHint":true,"openWorldHint":true}},
      {"name":"click","title":"Click a page control","description":"Click a link or button from read_page. May submit a form. Read the page again to check the result.",
       "inputSchema":{"type":"object","required":["id","element"],"properties":{"id":{"type":"string","description":"Tab id."},"element":{"type":"string","description":"Control id from read_page."}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":true}},
      {"name":"fill","title":"Fill a text field","description":"Replace a web field's text. Not for passwords. The site may act on changes immediately.",
       "inputSchema":{"type":"object","required":["id","element","text"],"properties":{"id":{"type":"string","description":"Tab id."},"element":{"type":"string","description":"Control id from read_page."},"text":{"type":"string"}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":true}},
      {"name":"close_tab","title":"Close a tab","description":"Closes a tab. What was typed in its page and not sent is lost.",
       "inputSchema":{"type":"object","required":["id"],"properties":{"id":{"type":"string","description":"The tab's id."}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":true}}
    ]
    """
}
