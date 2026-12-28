import Foundation

/// The person's Chrome, through its own scripting interface: its tabs, and the text of a page. The person's place is kept: nothing comes to the
/// front, and the tab they are on stays the one they are on. Incognito windows are left out of everything.
final class ChromeCapability: Forbiddable, @unchecked Sendable {
    private static let setting = "chrome-allowed"

    let name = "chrome", title = "Chrome", symbol = "globe"
    let summary = "Open and close tabs, read pages, click, choose and fill in forms."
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
            let page = try await Self.answer(ChromePage.self, ["read", try id(), wanted.controls == true || wanted.find != nil ? String(UUID().uuidString.prefix(8)) : "", wanted.find ?? ""])
            let part = Part(of: page.text, from: wanted.start ?? 0)
            return ChromePage(title: page.title, url: page.url, text: part.text, next: part.next, controls: page.controls, moreControls: page.moreControls == true ? true : nil)
        case "click", "fill", "choose":
            guard let element = wanted.element, !element.isEmpty else { throw failed("element is required") }
            var arguments = [tool, try id(), element]
            if tool == "fill" {
                guard let text = wanted.text else { throw failed("text is required") }
                arguments += [text] + (wanted.enter == true ? ["enter"] : [])
            }
            if tool == "choose" {
                guard let option = wanted.option else { throw failed("option is required") }
                arguments.append(option)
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
    function interact(what, tab, key, text, enter) {
      const stale = {error: "The control changed or is gone; read the page with controls again."};
      if (!/^https?:$/.test(location.protocol)) return stale;
      const slot = Symbol.for("waypoint.control"), said = text => (text || "").replace(/\s+/g, " ").trim();
      const typed = ["text","search","email","url","tel","number","date","time","datetime-local","month","week"];
      const pressed = ["button","link","checkbox","radio","switch","tab","option","combobox","menuitem","menuitemcheckbox","menuitemradio","treeitem"];
      const usable = ["a[href]","button","input","textarea","select","summary","[contenteditable]", ...pressed.map(role => `[role=${role}]`)].join();
      // In the page's order, also inside web components and frames of the same site. Another site's frame is closed to the page, and so to this.
      function* usables(root) {
        for (const node of root.querySelectorAll("*")) {
          if (node.matches(usable)) yield node;
          if (node.shadowRoot) yield* usables(node.shadowRoot);
          if (node.tagName === "IFRAME" && node.getClientRects().length) {
            let inside = null;
            try { inside = node.contentDocument; } catch {}
            if (inside) yield* usables(inside);
          }
        }
      }
      // A label around a list has the list's options in its text.
      const without = label => {
        const copy = label?.cloneNode(true);
        copy?.querySelectorAll("select").forEach(list => list.remove());
        return copy?.textContent;
      };
      const controls = [], find = what === "read" ? said(text).toLowerCase() : "";
      let more = false;
      for (const node of usables(document)) {
        const view = node.ownerDocument.defaultView, tag = node.tagName, role = node.getAttribute("role");
        if (node.matches(":disabled") || node.closest('[inert],[aria-disabled="true"],[aria-hidden="true"]') ||
            !node.getClientRects().length || view.getComputedStyle(node).visibility !== "visible") continue;
        const input = tag === "INPUT", link = tag === "A", menu = tag === "SELECT";
        const rich = !input && tag !== "TEXTAREA" && node.isContentEditable;
        if (rich && node.parentElement?.isContentEditable) continue; // a part of one already listed
        const field = tag === "TEXTAREA" || rich || (input && typed.includes(node.type));
        if (field && (node.readOnly || node.getAttribute("aria-readonly") === "true") || input && !field && !["button","submit","checkbox","radio"].includes(node.type)) continue;
        if (link && !/^https?:$/.test(node.protocol) && !pressed.includes(role)) continue;
        const action = field ? "fill" : menu ? "choose" : "click";
        const named = (node.getAttribute("aria-labelledby") || "").split(/\s+/).map(id => id && node.getRootNode().getElementById?.(id)?.innerText || "").join(" ");
        const label = said(node.getAttribute("aria-label")) || said(named) || said(menu ? without(node.labels?.[0]) : node.labels?.[0]?.innerText) || (!menu && !rich && said(node.innerText)) ||
          said(node.placeholder || node.getAttribute("aria-placeholder") || node.title || (input && ["button","submit"].includes(node.type) && node.value) || node.name);
        const checked = ["checkbox","radio"].includes(node.type) ? node.checked :
          ["aria-checked","aria-selected","aria-pressed"].map(name => node.getAttribute(name)).filter(v => v === "true" || v === "false").map(v => v === "true")[0];
        // What the control is, to tell it has changed since it was listed. Not the page's address: a page such as Maps rewrites it as it
        // settles, and a page left for another takes its controls, and the ids kept on them, with it.
        const signature = JSON.stringify([tab, node.type, node.name, label, node.href, node.form?.action, checked, action]);
        if (what === "read") {
          if (find && !label.toLowerCase().includes(find)) continue;
          if (controls.length === 200) { more = true; break; }
          const id = key + "." + (controls.length + 1);
          node[slot] = {id, signature};
          const told = {id, action, label: label.slice(0, 200)};
          if (field) { const value = rich ? node.innerText.trim() : node.value; if (value) told.value = value.slice(0, 200); }
          if (menu) {
            told.value = [...node.selectedOptions].map(o => said(o.label)).join(", ");
            told.options = [...node.options].filter(o => !o.disabled).slice(0, 300).map(o => said(o.label));
          }
          if (checked !== undefined) told.checked = checked;
          if (node.required || node.getAttribute("aria-required") === "true") told.required = true;
          if (node.hasAttribute("aria-expanded")) told.expanded = node.getAttribute("aria-expanded") === "true";
          controls.push(told);
        } else if (node[slot]?.id === key) {
          if (node[slot].signature !== signature || what !== action) return stale;
          const changed = () => { for (const type of ["input", "change"]) node.dispatchEvent(new view.Event(type, {bubbles: true})); };
          if (menu) {
            const choices = [...node.options].filter(o => !o.disabled);
            const choice = choices.find(o => said(o.label) === said(text)) || choices.find(o => said(o.label).toLowerCase() === said(text).toLowerCase());
            if (!choice) return {error: "It has no such option; read the page with controls for the ones it has."};
            delete node[slot];
            choice.selected = true;
            changed();
            return choice.selected ? {result: "chosen"} : {error: "The page did not keep the choice; read the page again."};
          }
          delete node[slot];
          if (rich) {
            node.focus();
            const all = node.ownerDocument.createRange();
            all.selectNodeContents(node);
            view.getSelection().removeAllRanges();
            view.getSelection().addRange(all);
            // As typing does it, which is what an editor listens for.
            node.ownerDocument.execCommand(text ? "insertText" : "delete", false, text);
            if (said(node.innerText) !== said(text)) return {error: "The editor did not keep the text as given; read the page again."};
          } else if (field) {
            const proto = input ? view.HTMLInputElement.prototype : view.HTMLTextAreaElement.prototype;
            Object.getOwnPropertyDescriptor(proto, "value").set.call(node, text);
            changed();
            if (node.value !== text) return {error: "The field did not keep the text; read the page again. A date is written 2026-01-31, a time 14:05."};
          }
          if (field) {
            if (!enter) return {result: "filled"};
            const press = type => node.dispatchEvent(new view.KeyboardEvent(type, {key: "Enter", code: "Enter", keyCode: 13, which: 13, bubbles: true, cancelable: true, composed: true}));
            const go = press("keydown") && press("keypress");
            press("keyup");
            if (go && input) node.form?.requestSubmit();
            return {result: "filled, and Return pressed"};
          }
          // Where a mouse would press it: in view, at its centre, on whatever is on top there when that is the control or inside it (an
          // icon in an icon-only button), which is where a page that handles clicks for the whole document looks for what was pressed.
          node.scrollIntoView({block: "center", inline: "center"});
          const box = node.getBoundingClientRect();
          const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
          const top = node.ownerDocument.elementFromPoint(x, y);
          const target = top && (top === node || node.contains(top)) ? top : node;
          // Everything a mouse does, in its order: it comes over the control, goes down, and up. Many menus open as the button goes down.
          const mouse = {cancelable: true, composed: true, view, button: 0, detail: 1, clientX: x, clientY: y};
          for (const type of ["pointerover", "pointerenter", "mouseover", "mouseenter", "pointermove", "mousemove", "pointerdown", "mousedown", "pointerup", "mouseup"]) {
            const [buttons, bubbles] = [type.endsWith("down") ? 1 : 0, !type.endsWith("enter")];
            target.dispatchEvent(type.startsWith("pointer") ? new view.PointerEvent(type, {...mouse, bubbles, buttons, pointerId: 1, pointerType: "mouse", isPrimary: true})
              : new view.MouseEvent(type, {...mouse, bubbles, buttons}));
          }
          if (typeof target.click === "function") target.click(); else target.dispatchEvent(new view.MouseEvent("click", {...mouse, bubbles: true}));
          return {result: "click dispatched"};
        }
      }
      // Those whose label is what was asked for come first: "Save" before "Saved".
      if (find) controls.sort((a, b) => (b.label.toLowerCase() === find) - (a.label.toLowerCase() === find));
      return what === "read" ? {controls, more} : stale;
    }
    """#

    /// The page's text, and that of the frames in it that are of the same site.
    static let pageText = #"""
    function pageText() {
      const texts = [document.body ? document.body.innerText : ""];
      for (const frame of document.querySelectorAll("iframe")) {
        if (!frame.getClientRects().length) continue;
        try { texts.push(frame.contentDocument.body.innerText); } catch {}
      }
      return texts.filter(text => text.trim()).join("\n\n");
    }
    """#

    static let script = """
    \(interact)
    \(pageText)
    function run([what, given, key, text, enter]) {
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
        const args = JSON.stringify([what, given, key, text, enter === "enter"]);
        const result = JSON.parse(tab.execute({javascript: "JSON.stringify((" + interact.toString() + ")(..." + args + "))"}));
        if (!result || result.error) throw new Error(result && result.error || "Read the page again before retrying");
        return result;
      }
      if (["click", "fill", "choose"].includes(what)) {
        // A page only draws what it shows, and Chrome holds back a hidden tab: what a click opens would never appear. So a tab acted on is
        // brought to the front of its window first (not the window to the front of the screen), and given a moment to be shown.
        if (w.activeTabIndex() - 1 !== at) {
          w.activeTabIndex = at + 1;
          for (let i = 0; i < 20 && tab.execute({ javascript: "document.visibilityState" }) !== "visible"; i++) delay(0.05);
        }
        return JSON.stringify(interactWithPage());
      }
      if (what === "read") {
        for (let i = 0; i < 40 && tab.loading(); i++) delay(0.25);
        const said = tab.execute({ javascript: "(" + pageText.toString() + ")()" });
        const { controls, more } = key ? interactWithPage() : {};
        return JSON.stringify({ title: tab.title() || "", url: tab.url() || "", text: said || "", controls, more_controls: more });
      }
      if (what !== "close") throw new Error("Unknown tab operation");
      const closing = told(tab, w.activeTabIndex() - 1 === at);
      tab.close();
      return JSON.stringify(closing);
    }
    """
}

struct TabRequest: Decodable { var id, url, element, text, option, find: String?; var start: Int?; var controls, enter: Bool? }

struct ChromeTab: Codable { let id, title, url: String; let active: Bool }

struct ChromePage: Codable {
    let title, url, text: String
    /// Where to read on from, when there is more.
    var next: Int?
    struct Control: Codable { let id, action, label: String; var value: String?; var options: [String]?; var checked, required, expanded: Bool? }
    var controls: [Control]?
    /// There are more than were listed.
    var moreControls: Bool?
}

extension ChromeCapability {
    static let definitions = """
    [
      {"name":"list_tabs","title":"List tabs","description":"The tabs open in the person's Chrome, with their ids. active is the one showing in its window. Incognito windows are left out.",
       "inputSchema":{"type":"object","properties":{}},"annotations":{"readOnlyHint":true}},
      {"name":"open_page","title":"Open a page","description":"Opens a web page in a new tab, signed in as the person is, without moving them from the tab they are on. Waits for it to load, and gives the tab's id. click, fill and choose bring it to the front of its window, as a page draws only what is shown.",
       "inputSchema":{"type":"object","required":["url"],"properties":{"url":{"type":"string","format":"uri","description":"A whole http or https address."}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":true}},
      {"name":"read_page","title":"Read a page","description":"The text of a tab's page. A long page comes in parts: when next is given, ask again with it as start. Set controls to true for up to 200 things to use on it: links and buttons to click, fields to fill, lists to choose from, with what each holds now. When more_controls is true, or on a busy page, give find: controls whose label is exactly it come first.",
       "inputSchema":{"type":"object","required":["id"],"properties":{"id":{"type":"string","description":"The tab's id."},"start":{"type":"integer","minimum":0},"controls":{"type":"boolean"},"find":{"type":"string","description":"Only controls with this in their label."}}},
       "annotations":{"readOnlyHint":true,"openWorldHint":true}},
      {"name":"click","title":"Click a page control","description":"Click a link, button, checkbox, tab or menu item from read_page, as a mouse would at its centre. Brings its tab to the front of its window first. May submit a form. Read the page again to check the result: a menu's items are listed only once it is open.",
       "inputSchema":{"type":"object","required":["id","element"],"properties":{"id":{"type":"string","description":"Tab id."},"element":{"type":"string","description":"Control id from read_page."}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":true}},
      {"name":"fill","title":"Fill a field","description":"Replace what a field or a text editor holds. A date is written 2026-01-31, a time 14:05. Not for passwords. Brings its tab to the front of its window first. The site may act on changes immediately.",
       "inputSchema":{"type":"object","required":["id","element","text"],"properties":{"id":{"type":"string","description":"Tab id."},"element":{"type":"string","description":"Control id from read_page."},"text":{"type":"string"},"enter":{"type":"boolean","description":"Press Return after, which searches, sends or submits on many pages."}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":true}},
      {"name":"choose","title":"Choose from a list","description":"Choose an option in a drop-down list from read_page. Brings its tab to the front of its window first. The site may act on it immediately, and show more fields: read the page again.",
       "inputSchema":{"type":"object","required":["id","element","option"],"properties":{"id":{"type":"string","description":"Tab id."},"element":{"type":"string","description":"Control id from read_page."},"option":{"type":"string","description":"As listed in its options."}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":true}},
      {"name":"close_tab","title":"Close a tab","description":"Closes a tab. What was typed in its page and not sent is lost.",
       "inputSchema":{"type":"object","required":["id"],"properties":{"id":{"type":"string","description":"The tab's id."}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":true}}
    ]
    """
}
