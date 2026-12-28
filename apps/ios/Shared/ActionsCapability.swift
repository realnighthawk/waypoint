import Contacts
import Foundation
import MapKit

/// What needs the person's tap: directions, a message, a call, a shortcut. Each is prepared here and started by them (Handoff).
final class ActionsCapability: OnDevice {
    let name = "actions"
    let title = "Actions"
    let symbol = "hand.tap"
    let summary = "Directions, messages, email, calls, music, links and shortcuts you start with a tap."
    let privacyPane: String? = nil

    static let definitions = """
    [{"name":"start_navigation","title":"Start navigation",
      "description":"Offers the person turn-by-turn directions, in Apple Maps or Google Maps. They see the place and the travel time, and guidance begins when they tap. Say that it is waiting for their tap, not that it has started: you are not told.",
      "inputSchema":{"type":"object","properties":{
        "to":{"type":"string","description":"An address or a place. The nearest that fits is taken; the answer says which"},
        "by":{"type":"string","enum":["car","walking","transit","cycling"],"description":"car unless said"},
        "app":{"type":"string","enum":["apple_maps","google_maps"],"description":"apple_maps unless they prefer the other"}},"required":["to"],"additionalProperties":false},
      "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":true}},
     {"name":"write_message","title":"Write a message",
      "description":"Writes a text message for the person to look over and send themselves in Messages. It is not sent until they press Send, and you are not told whether they did.",
      "inputSchema":{"type":"object","properties":{
        "to":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":10,"description":"Phone numbers or iMessage email addresses, not names: look a name up in contacts first"},
        "text":{"type":"string"}},"required":["to","text"],"additionalProperties":false},
      "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":true}},
     {"name":"call","title":"Call someone",
      "description":"Offers the person a call. It starts when they tap, and you are not told whether they did.",
      "inputSchema":{"type":"object","properties":{
        "to":{"type":"string","description":"A phone number, or for FaceTime an email address too. Not a name: look it up in contacts first"},
        "with":{"type":"string","enum":["phone","facetime","facetime_audio"],"description":"phone unless said"}},"required":["to"],"additionalProperties":false},
      "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":true}},
     {"name":"write_email","title":"Write an email",
      "description":"Writes an email for the person to look over and send themselves in their mail app. It is not sent until they press Send, and you are not told whether they did.",
      "inputSchema":{"type":"object","properties":{
        "to":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":20,"description":"Email addresses, not names: look a name up in contacts first"},
        "cc":{"type":"array","items":{"type":"string"},"maxItems":20},
        "subject":{"type":"string"},
        "body":{"type":"string","description":"Plain text"},
        "app":{"type":"string","enum":["default","gmail"],"description":"default is the mail app the phone is set to"}},"required":["to","subject","body"],"additionalProperties":false},
      "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":true}},
     {"name":"play_music","title":"Play music",
      "description":"Offers to play something in the Music app. It plays when they tap, if they have Apple Music, and you are not told whether they did. The answer says what was found: check that it is what they meant.",
      "inputSchema":{"type":"object","properties":{
        "what":{"type":"string","minLength":1,"description":"The name. For a song or an album, add the artist to get the right one"},
        "kind":{"type":"string","enum":["song","album","artist","playlist"],"description":"playlist means one in their own library, by its exact name"}},"required":["what","kind"],"additionalProperties":false},
      "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":true}},
     {"name":"open_link","title":"Open a link in its app",
      "description":"Offers to open an https link. It opens in that site's app if the phone has it, else in the browser, and only when they tap: you are not told whether they did. Good for YouTube (youtube.com/watch?v=… or /results?search_query=…), Spotify (open.spotify.com/track/…, /album/…, /playlist/… or /search/…), LinkedIn (linkedin.com/in/… or /search/results/people/?keywords=…) and most others. Prefer the exact page, looked up first, to a search, and never guess an id. It only opens the page: it presses nothing there.",
      "inputSchema":{"type":"object","properties":{
        "url":{"type":"string","format":"uri","maxLength":2000},
        "why":{"type":"string","description":"What it is, in a few words: the video's title, say"}},"required":["url"],"additionalProperties":false},
      "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":true}},
     {"name":"run_shortcut","title":"Run a shortcut",
      "description":"Offers to run one of the shortcuts the person made in the Shortcuts app, which can work other apps and settings. It runs when they tap, and you are not told whether they did or what came of it. iOS lists shortcuts to no app, so the name must be known: ask the person for it.",
      "inputSchema":{"type":"object","properties":{
        "name":{"type":"string","minLength":1,"description":"Its exact name"},
        "input":{"type":"string","description":"Text to give it"}},"required":["name"],"additionalProperties":false},
      "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":true}},
     {"name":"add_clock_alarm","title":"Add an alarm to the Clock app, with a tap",
      "description":"Offers an alarm in Apple's Clock app, for the next time it is that time of day. For when the person asks you for a single alarm: they are there to tap, and it is in the list they know. It is NOT set until they tap, and you are not told whether they did, so say that it is waiting for their tap. When nobody is there to tap, or for a timer or an alarm that repeats, use set_alarm if you have it, and never both for one alarm. A shortcut of theirs named Waypoint Alarm does it. If they say the shortcut is missing, offer set_alarm instead, which needs none; or they can make it once, with one action, Clock's Create Alarm, and Shortcut Input as its time.",
      "inputSchema":{"type":"object","properties":{
        "time":{"type":"string","pattern":"^([01][0-9]|2[0-3]):[0-5][0-9]$","description":"24-hour, where the phone is, such as 07:00"},
        "why":{"type":"string","description":"What it is for, shown to the person when they are asked"}},"required":["time"],"additionalProperties":false},
      "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":false}}]
    """

    private struct Trip: Decodable {
        enum Way: String, Decodable { case car, walking, transit, cycling }
        let to: String
        let by: Way?
        let app: MapsApp?
        enum MapsApp: String, Decodable { case apple = "apple_maps", google = "google_maps" }
    }
    private struct Message: Decodable { let to: [String]; let text: String }
    private struct Dial: Decodable {
        enum With: String, Decodable { case phone, facetime, facetimeAudio = "facetime_audio" }
        let to: String
        let with: With?
    }
    private struct Shortcut: Decodable { let name: String; let input: String? }
    private struct Wake: Decodable { let time: String; let why: String? }
    private struct Email: Decodable { let to: [String]; let cc: [String]?; let subject, body: String; let app: MailApp?; enum MailApp: String, Decodable { case `default`, gmail } }
    private struct Link: Decodable { let url: String; let why: String? }
    private struct Tune: Decodable { let what: String; let kind: Catalog.Kind }
    struct Shown: Encodable { let waitingForTap = true; let shown: String; let place: MapsCapability.Place? }

    var allowed: Bool { Station.choices.bool(forKey: "actions-allowed") }
    func ask() async -> Bool { Station.choices.set(true, forKey: "actions-allowed"); return true }

    func about(tool: String, arguments: String) throws -> String? {
        let input = Data(arguments.utf8)
        return switch tool {
        case "start_navigation": (try? Wire.decoder.decode(Trip.self, from: input)).map { "directions to \($0.to)" }
        case "write_message": (try? Wire.decoder.decode(Message.self, from: input)).map { "a message to \($0.to.map(Self.person).formatted())" }
        case "call": (try? Wire.decoder.decode(Dial.self, from: input)).map { "a call to \(Self.person($0.to))" }
        case "write_email": (try? Wire.decoder.decode(Email.self, from: input)).map { "an email to \($0.to.map(Self.person).formatted())" }
        case "play_music": (try? Wire.decoder.decode(Tune.self, from: input)).map { "music, “\($0.what)”" }
        case "open_link": (try? Wire.decoder.decode(Link.self, from: input)).flatMap { Self.link($0.url) }.map { "a link to \(Self.site($0))" }
        case "run_shortcut": (try? Wire.decoder.decode(Shortcut.self, from: input)).map { "the shortcut “\($0.name)”" }
        case "add_clock_alarm": (try? Wire.decoder.decode(Wake.self, from: input)).map { "an alarm for \($0.time)" }
        default: nil
        }
    }

    func run(_ tool: String, _ input: Data) async throws -> any Encodable { try await run(tool, input, for: Caller(agent: nil, by: "You")) }

    func run(_ tool: String, _ input: Data, for caller: Caller) async throws -> any Encodable {
        let by = caller.by
        switch tool {
        case "start_navigation":
            let asked = try Wire.decoder.decode(Trip.self, from: input)
            let (place, minutes) = try await MapsCapability().reach(asked.to, by: asked.by?.rawValue ?? "car")
            let google = asked.app == .google
            let url = (google ? Self.googleDirections : Self.directions)(place.latitude, place.longitude, asked.by?.rawValue ?? "car")
            let detail = [minutes.map { "\(Int($0)) min" }, place.address?.replacingOccurrences(of: "\n", with: ", ")].compactMap(\.self).joined(separator: " · ")
            return try await offer("Start directions to \(place.name ?? asked.to)\(google ? " in Google Maps" : "")?", detail, by, .open(url), "arrow.triangle.turn.up.right.diamond", place)
        case "write_message":
            let asked = try Wire.decoder.decode(Message.self, from: input)
            guard asked.to.allSatisfy(Self.reachable) else { throw failed("to takes phone numbers or email addresses, not names; look names up in contacts") }
            return try await offer("Message \(asked.to.map(Self.person).formatted())?", "“\(asked.text)”", by, .message(to: asked.to, text: asked.text), "message", nil)
        case "call":
            let asked = try Wire.decoder.decode(Dial.self, from: input)
            guard let url = Self.dial(asked.to, with: asked.with ?? .phone) else { throw failed("to takes a phone number, not a name; look the name up in contacts") }
            let how = switch asked.with ?? .phone { case .phone: "Call"; case .facetime: "FaceTime"; case .facetimeAudio: "FaceTime Audio with" }
            return try await offer("\(how) \(Self.person(asked.to))?", asked.to, by, .open(url), asked.with == .facetime ? "video" : "phone", nil)
        case "write_email":
            let asked = try Wire.decoder.decode(Email.self, from: input)
            guard let url = Self.email(to: asked.to, cc: asked.cc ?? [], subject: asked.subject, body: asked.body, gmail: asked.app == .gmail) else { throw failed("to and cc take email addresses, not names; look names up in contacts") }
            return try await offer("Email \((asked.to + (asked.cc ?? [])).map(Self.person).formatted())\(asked.app == .gmail ? " in Gmail" : "")?", "\(asked.subject): “\(asked.body)”", by, .open(url), "envelope", nil)
        case "play_music":
            let asked = try Wire.decoder.decode(Tune.self, from: input)
            if asked.kind == .playlist { return try await offer("Play your playlist “\(asked.what)”?", "In the Music app", by, .playlist(asked.what), "music.note.list", nil) }
            let found = try await Catalog.find(asked.what, asked.kind)
            return try await offer("Play \(asked.kind == .artist ? "songs by \(found.name)" : "“\(found.name)”")?", found.by ?? "In the Music app", by, .play(songs: found.songs, page: found.page), "music.note", nil)
        case "open_link":
            let asked = try Wire.decoder.decode(Link.self, from: input)
            guard let url = Self.link(asked.url) else { throw failed("url takes an https address") }
            // The address itself too: what an agent says of it is not proof of where it goes.
            let address = url.absoluteString.dropFirst("https://".count)
            return try await offer("Open \(Self.site(url))?", [asked.why.map { "“\($0)”" }, address.count > 90 ? address.prefix(89) + "…" : String(address)].compactMap(\.self).joined(separator: "\n"), by, .open(url), "link", nil)
        case "run_shortcut":
            let asked = try Wire.decoder.decode(Shortcut.self, from: input)
            let detail = asked.input.map { "With “\($0)”" } ?? "From your Shortcuts"
            return try await offer("Run the shortcut “\(asked.name)”?", detail, by, .open(Self.shortcut(asked.name, input: asked.input)), "square.2.layers.3d", nil)
        case "add_clock_alarm":
            let asked = try Wire.decoder.decode(Wake.self, from: input)
            guard let time = Self.clock(asked.time) else { throw failed("time takes hours and minutes, such as 07:00") }
            return try await offer("Add an alarm to Clock for \(time)?", asked.why ?? "In the Clock app", by, .open(Self.shortcut("Waypoint Alarm", input: asked.time)), "alarm", nil)
        default: throw failed("no tool named \(tool)")
        }
    }

    private func offer(_ title: String, _ detail: String, _ by: String, _ action: Handoff.Action, _ symbol: String, _ place: MapsCapability.Place?) async throws -> Shown {
        try await Handoff(id: UUID(), title: title, detail: detail, by: by, at: .now, action: action, symbol: symbol).show()
        return Shown(shown: title, place: place)
    }

    /// Guidance begins by itself a second after Maps opens.
    static func directions(latitude: Double, longitude: Double, by way: String) -> URL {
        let mode = ["car": "driving", "walking": "walking", "transit": "transit", "cycling": "cycling"][way] ?? "driving"
        return URL(string: "https://maps.apple.com/directions?destination=\(latitude),\(longitude)&mode=\(mode)&start=1")!
    }

    static func googleDirections(latitude: Double, longitude: Double, by way: String) -> URL {
        let mode = ["walking": "walking", "transit": "transit", "cycling": "bicycling"][way] ?? "driving"
        return URL(string: "https://www.google.com/maps/dir/?api=1&destination=\(latitude),\(longitude)&travelmode=\(mode)&dir_action=navigate")!
    }

    /// An https address with nothing in it that hides where it goes.
    static func link(_ text: String) -> URL? {
        guard text.count <= 2000, let url = URL(string: text), url.scheme?.lowercased() == "https", let host = url.host(), host.contains("."), url.user() == nil, url.password() == nil, url.port == nil else { return nil }
        return url
    }

    /// Whose it is: an app's name only for its own address, else the address.
    static func site(_ url: URL) -> String {
        let host = (url.host() ?? "").lowercased()
        let known = ["youtube.com": "YouTube", "youtu.be": "YouTube", "open.spotify.com": "Spotify", "linkedin.com": "LinkedIn"]
        return known[host] ?? ["www.", "m."].lazy.compactMap { host.hasPrefix($0) ? known[String(host.dropFirst($0.count))] : nil }.first ?? host
    }

    /// Everything but letters and digits escaped, so that a name or a text can say no more in an address than it should.
    private static func escaped(_ text: String) -> String {
        text.addingPercentEncoding(withAllowedCharacters: CharacterSet(charactersIn: "a"..."z").union(CharacterSet(charactersIn: "A"..."Z")).union(CharacterSet(charactersIn: "0"..."9"))) ?? ""
    }

    /// Opens whichever mail app the person has chosen, or Gmail.
    static func email(to: [String], cc: [String], subject: String, body: String, gmail: Bool = false) -> URL? {
        guard !to.isEmpty, (to + cc).allSatisfy(isEmail) else { return nil }
        let list = { (some: [String]) in some.map { escaped($0).replacingOccurrences(of: "%40", with: "@") }.joined(separator: ",") }
        let lines = escaped(body.replacingOccurrences(of: "\r\n", with: "\n")).replacingOccurrences(of: "%0A", with: "%0D%0A")
        return URL(string: (gmail ? "googlegmail:///co?to=\(list(to))&" : "mailto:\(list(to))?") + (cc.isEmpty ? "" : "cc=\(list(cc))&") + "subject=\(escaped(subject))&body=\(lines)")
    }

    static func shortcut(_ name: String, input: String?) -> URL {
        return URL(string: "shortcuts://run-shortcut?name=\(escaped(name))" + (input.map { "&input=text&text=\(escaped($0))" } ?? ""))!
    }

    /// A time of day as this phone writes it.
    static func clock(_ time: String) -> String? {
        guard let parts = time.wholeMatch(of: /([01][0-9]|2[0-3]):([0-5][0-9])/), let hour = Int(parts.1), let minute = Int(parts.2) else { return nil }
        return Calendar.current.date(from: DateComponents(year: 2026, month: 1, day: 1, hour: hour, minute: minute))?.formatted(date: .omitted, time: .shortened)
    }

    static func reachable(_ to: String) -> Bool { number(to) != nil || isEmail(to) }
    private static func isEmail(_ to: String) -> Bool { to.wholeMatch(of: /[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}/) != nil }
    /// Digits as dialed. None of the marks that make a phone do something else (`*` and `#`).
    private static func number(_ to: String) -> String? {
        guard to.wholeMatch(of: /\+?[0-9 ().\-]{3,25}/) != nil else { return nil }
        let digits = to.filter { $0.isNumber || $0 == "+" }
        return digits.count >= 3 ? digits : nil
    }
    private static func dial(_ to: String, with: Dial.With) -> URL? {
        let whom = number(to) ?? (with != .phone && isEmail(to) ? to : nil)
        let scheme = switch with { case .phone: "tel"; case .facetime: "facetime"; case .facetimeAudio: "facetime-audio" }
        return whom.flatMap { URL(string: "\(scheme)://\($0)") }
    }
    static func url(toCall to: String) -> URL? { dial(to, with: .phone) }

    /// Whose number it is, from this phone's own contacts, so that a name is never an agent's word for it.
    private static func person(_ to: String) -> String {
        guard ContactsCapability.mayRead else { return to }
        let who = isEmail(to) ? CNContact.predicateForContacts(matchingEmailAddress: to) : CNContact.predicateForContacts(matching: CNPhoneNumber(stringValue: to))
        let found = try? CNContactStore().unifiedContacts(matching: who, keysToFetch: [CNContactFormatter.descriptorForRequiredKeys(for: .fullName)])
        return found?.first.flatMap { CNContactFormatter.string(from: $0, style: .fullName) } ?? to
    }
}
