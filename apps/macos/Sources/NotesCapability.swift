import Foundation

/// The person's notes, through Notes' own scripting interface. Nothing is deleted, and a note a script would damage is not changed.
final class NotesCapability: Forbiddable, @unchecked Sendable {
    private static let setting = "notes-allowed"

    let name = "notes", title = "Notes", symbol = "note.text"
    let summary = "Find, read, create and add to notes."
    let privacyPane: String? = "Privacy_Automation"
    /// As with Chrome: macOS tells only while Notes is open, and still checks each call.
    var allowed: Bool { UserDefaults.standard.bool(forKey: Self.setting) }

    func ask() async -> Bool {
        let yes = (try? await AppScript.run(Self.script, ["ask"], app: title, within: .seconds(120))) != nil
        UserDefaults.standard.set(yes, forKey: Self.setting)
        return yes
    }
    func forbid() { UserDefaults.standard.set(false, forKey: Self.setting) }

    func run(_ tool: String, _ input: Data) async throws -> any Encodable {
        let wanted = try Wire.decoder.decode(NoteRequest.self, from: input)
        func id() throws -> String {
            guard let id = wanted.id else { throw failed("id is required") }
            return id
        }
        func text() throws -> String {
            guard let text = wanted.text, !text.isEmpty else { throw failed("text is required") }
            return text
        }
        switch tool {
        case "find_notes": return try await ask([NoteInfo].self, ["find", wanted.search ?? "", wanted.folder ?? ""])
        case "read_note":
            let note = try await ask(Note.self, ["read", try id()])
            let part = Part(of: note.text, from: wanted.start ?? 0)
            return NotePart(id: note.id, title: note.title, folder: note.folder, text: part.text, next: part.next)
        case "create_note":
            guard let title = wanted.title, !title.isEmpty else { throw failed("title is required") }
            return try await ask(NoteInfo.self, ["create", "<h1>\(Self.escaped(title))</h1>" + Self.html(wanted.text ?? ""), wanted.folder ?? ""])
        case "add_to_note": return try await ask(NoteInfo.self, ["add", try id(), Self.html(try text())])
        default: throw failed("no tool \(tool)")
        }
    }

    private func ask<Answer: Decodable>(_ answer: Answer.Type, _ arguments: [String]) async throws -> Answer {
        try await AppScript.answer(answer, Self.script, arguments, app: title, within: .seconds(60))
    }

    /// Plain text as Notes takes it, a line each, so nothing in it is read as markup.
    static func html(_ text: String) -> String {
        text.isEmpty ? "" : text.split(separator: "\n", omittingEmptySubsequences: false).map { "<div>\($0.isEmpty ? "<br>" : escaped(String($0)))</div>" }.joined()
    }

    static func escaped(_ text: String) -> String {
        text.replacing("&", with: "&amp;").replacing("<", with: "&lt;").replacing(">", with: "&gt;")
    }

    static let script = """
    function run([what, given, more]) {
      const notes = Application("Notes");
      if (what === "ask") { notes.folders.length; return "yes"; }
      const folders = () => notes.folders().filter(f => f.name() !== "Recently Deleted");
      const named = name => {
        const found = folders().find(f => f.name().toLowerCase() === name.toLowerCase());
        if (!found) throw new Error("no folder named " + name);
        return found;
      };
      const find = id => {
        const note = notes.notes.byId(id);
        try { note.name(); } catch (e) { throw new Error("no note " + id); }
        return note;
      };
      const open = note => { if (note.passwordProtected()) throw new Error("that note is locked"); return note; };
      const told = note => ({ id: note.id(), title: note.name() || "", folder: note.container().name(), modified: note.modificationDate().toISOString() });
      if (what === "find") {
        const seen = new Set(), found = [];
        for (const f of more ? [named(more)] : folders()) {
          const from = given ? f.notes.whose({ _or: [{ name: { _contains: given } }, { plaintext: { _contains: given } }] }) : f.notes;
          const [ids, titles, dates, folder] = [from.id(), from.name(), from.modificationDate(), f.name()];
          ids.forEach((id, i) => {
            if (seen.has(id)) return;
            seen.add(id);
            found.push({ id, title: titles[i] || "", folder, modified: dates[i].toISOString() });
          });
        }
        return JSON.stringify(found.sort((a, b) => b.modified.localeCompare(a.modified)).slice(0, 50));
      }
      if (what === "read") {
        const note = open(find(given));
        return JSON.stringify({ ...told(note), text: note.plaintext() || "" });
      }
      if (what === "create") {
        const note = notes.Note({ body: given });
        (more ? named(more) : notes.defaultAccount().defaultFolder()).notes.push(note);
        return JSON.stringify(told(note));
      }
      // Writing a note's body back turns its checklists into plain bullets and can drop what is attached.
      const note = open(find(given)), body = note.body();
      if (note.attachments.length || /<(ul|ol|table|img|object)\\b/i.test(body)) throw new Error("that note has a list, a table or an attachment, which adding to it here would damage");
      note.body = body + more;
      return JSON.stringify(told(note));
    }
    """
}

struct NoteRequest: Decodable { var id, search, folder, title, text: String?; var start: Int? }
struct NoteInfo: Codable { let id, title, folder: String; let modified: Date }
struct Note: Decodable { let id, title, folder, text: String }
struct NotePart: Encodable {
    let id, title, folder, text: String
    let next: Int?
}

extension NotesCapability {
    static let definitions = """
    [
      {"name":"find_notes","title":"Find notes","description":"The person's notes, latest changed first, up to 50: all, or those with some text in them or in a folder.",
       "inputSchema":{"type":"object","properties":{
         "search":{"type":"string","description":"Only notes with this in their title or text."},"folder":{"type":"string","description":"Only this folder, by name."}}},
       "annotations":{"readOnlyHint":true}},
      {"name":"read_note","title":"Read a note","description":"A note's text. A long one comes in parts: when next is given, ask again with it as start. Locked notes are refused.",
       "inputSchema":{"type":"object","required":["id"],"properties":{"id":{"type":"string"},"start":{"type":"integer","minimum":0}}},
       "annotations":{"readOnlyHint":true}},
      {"name":"create_note","title":"Create a note","description":"Creates a note, in the default folder unless one is named. The text is plain.",
       "inputSchema":{"type":"object","required":["title"],"properties":{"title":{"type":"string"},"text":{"type":"string"},"folder":{"type":"string"}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":false}},
      {"name":"add_to_note","title":"Add to a note","description":"Adds plain text at the end of a note. A note with a list, a table or an attachment is refused, since this would damage it.",
       "inputSchema":{"type":"object","required":["id","text"],"properties":{"id":{"type":"string"},"text":{"type":"string"}}},
       "annotations":{"readOnlyHint":false,"destructiveHint":false}}
    ]
    """
}
