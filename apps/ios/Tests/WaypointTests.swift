import XCTest

final class PhoneTests: XCTestCase {
    func testTheToolsAreValidDefinitions() throws {
        for (definitions, names) in [(LocationCapability.definitions, ["current_location"]), (MapsCapability.definitions, ["find_places", "travel_time"]), (HealthCapability.definitions, ["daily", "workouts"]), (ContactsCapability.definitions, ["find_contact"])] {
            let tools = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(definitions.utf8)) as? [[String: Any]])
            XCTAssertEqual(tools.compactMap { $0["name"] as? String }, names)
            for tool in tools { XCTAssertEqual((tool["annotations"] as? [String: Any])?["readOnlyHint"] as? Bool, true) }
        }
    }

    func testWhatNeedsATapSaysSo() throws {
        let tools = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(ActionsCapability.definitions.utf8)) as? [[String: Any]])
        XCTAssertEqual(tools.compactMap { $0["name"] as? String }, ["start_navigation", "write_message", "call", "write_email", "play_music", "open_link", "run_shortcut", "add_clock_alarm"])
        for tool in tools { XCTAssertTrue((tool["description"] as? String)?.contains("you are not told") == true) }
        XCTAssertEqual(ActionsCapability.directions(latitude: 37.6, longitude: -122.4, by: "car").absoluteString, "https://maps.apple.com/directions?destination=37.6,-122.4&mode=driving&start=1")
    }

    /// What Tower seals for a Live Activity (common::seal, in Rust) opens on the Lock Screen, as that session's alone (ADR 0007 decision 5).
    func testASealedStepOpensWithItsSignsKeyAsItsSession() {
        let key = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=", sealed = "OCOyrGNloqK2xIvvdC5r+91vZwb5QjggLLNn/zLN3tMI5sfaOytFz0UAHpF62ZaoqQBqvqHeJ2kvWjqI"
        let sign = { (session: String, key: String?) in SessionActivity(session: session, key: key, headline: "", endsAt: .now, symbol: "") }
        XCTAssertEqual(sign("18f4-7", key).step(in: .init(sealed: sealed)), "Checking the build… 3 of 5 ✓")
        XCTAssertNil(sign("18f4-8", key).step(in: .init(sealed: sealed)), "another session's does not open")
        XCTAssertNil(sign("18f4-7", SessionActivity.newKey()).step(in: .init(sealed: sealed)), "nor with another key")
        XCTAssertEqual(sign("18f4-7", key).step(in: .init(step: "set by the app")), "set by the app")
        XCTAssertEqual(sign("18f4-7", key).step(in: .init(unshown: true)), "A new step. Open Waypoint to read it.")
        // As a push sends it.
        let pushed = try? JSONDecoder().decode(SessionActivity.ContentState.self, from: Data(#"{"sealed":"\#(sealed)"}"#.utf8))
        XCTAssertEqual(pushed.flatMap { sign("18f4-7", key).step(in: $0) }, "Checking the build… 3 of 5 ✓")
        XCTAssertNotNil(try? JSONDecoder().decode(SessionActivity.ContentState.self, from: Data("{}".utf8)), "an end's")
    }

    func testOnlyANumberIsDialed() {
        XCTAssertEqual(ActionsCapability.url(toCall: "+1 (408) 996-1010")?.absoluteString, "tel://+14089961010")
        for wrong in ["Priya", "*21*5551234#", "tel:911", "555;ext=1", "", "javascript:1", "me@example.com"] { XCTAssertNil(ActionsCapability.url(toCall: wrong), wrong) }
        for right in ["408 996 1010", "me@example.com"] { XCTAssertTrue(ActionsCapability.reachable(right), right) }
        for wrong in ["Priya", "#31#5551234", "a@b"] { XCTAssertFalse(ActionsCapability.reachable(wrong), wrong) }
    }

    func testAnEmailSaysNoMore() {
        XCTAssertEqual(ActionsCapability.email(to: ["a.b+c@example.com"], cc: [], subject: "Hi & bye?", body: "One\nbcc=x@y.com&two")?.absoluteString,
                       "mailto:a%2Eb%2Bc@example%2Ecom?subject=Hi%20%26%20bye%3F&body=One%0D%0Abcc%3Dx%40y%2Ecom%26two")
        XCTAssertEqual(ActionsCapability.email(to: ["a@b.co"], cc: ["c@d.co", "e@f.co"], subject: "", body: "")?.absoluteString, "mailto:a@b%2Eco?cc=c@d%2Eco,e@f%2Eco&subject=&body=")
        for wrong in [[], ["Priya"], ["a@b.co?bcc=x@y.co"], ["a@b.co,x@y.co"]] { XCTAssertNil(ActionsCapability.email(to: wrong, cc: [], subject: "", body: "")) }
    }

    func testALinkSaysWhereItGoes() throws {
        for (address, site) in [("https://www.youtube.com/watch?v=a", "YouTube"), ("https://youtu.be/a", "YouTube"), ("https://open.spotify.com/search/a", "Spotify"), ("https://www.linkedin.com/in/a", "LinkedIn"),
                                ("https://youtube.com.example.com/a", "youtube.com.example.com"), ("https://example.com/?a=youtube.com", "example.com")] {
            XCTAssertEqual(ActionsCapability.site(try XCTUnwrap(ActionsCapability.link(address))), site)
        }
        for wrong in ["http://example.com", "javascript:1", "tel:911", "shortcuts://run-shortcut?name=a", "https://youtube.com@example.com/", "https://localhost/", "youtube.com", ""] { XCTAssertNil(ActionsCapability.link(wrong), wrong) }
        XCTAssertEqual(ActionsCapability.email(to: ["a@b.co"], cc: [], subject: "Hi", body: "", gmail: true)?.absoluteString, "googlegmail:///co?to=a@b%2Eco&subject=Hi&body=")
    }

    func testACarShowsOnlyWhatIsForDriving() {
        let is_ = { (action: Handoff.Action) in Handoff(id: UUID(), title: "", detail: "", by: "", at: .now, action: action).isForDriving }
        for right in ["tel://5550100", "https://maps.apple.com/directions?destination=1,2", ActionsCapability.googleDirections(latitude: 1, longitude: 2, by: "car").absoluteString] { XCTAssertTrue(is_(.open(URL(string: right)!)), right) }
        for wrong in ["facetime://5550100", "mailto:a@b.co", "shortcuts://run-shortcut?name=a"] { XCTAssertFalse(is_(.open(URL(string: wrong)!)), wrong) }
        XCTAssertFalse(is_(.message(to: ["5550100"], text: "")))
        XCTAssertFalse(is_(.play(songs: ["1"], page: nil)))
    }

    func testAnAlbumIsItsSongs() throws {
        let answer = #"{"results":[{"wrapperType":"collection","collectionId":1,"collectionName":"A"},{"wrapperType":"track","trackId":2},{"wrapperType":"track","trackId":3}]}"#
        XCTAssertEqual(Catalog.songs(try JSONDecoder().decode(Catalog.Answer.self, from: Data(answer.utf8)).results), ["2", "3"])
    }

    func testAShortcutsNameSaysNoMore() {
        XCTAssertEqual(ActionsCapability.shortcut("Movie night", input: nil).absoluteString, "shortcuts://run-shortcut?name=Movie%20night")
        XCTAssertEqual(ActionsCapability.shortcut("A&input=clipboard#é", input: "x&y=1").absoluteString, "shortcuts://run-shortcut?name=A%26input%3Dclipboard%23%C3%A9&input=text&text=x%26y%3D1")
    }

    func testAnAlarmTakesATimeOfDay() {
        XCTAssertNotNil(ActionsCapability.clock("07:00"))
        for wrong in ["24:00", "7:00", "07:60", "07:00\nx", ""] { XCTAssertNil(ActionsCapability.clock(wrong), wrong) }
    }

    func testAnAlarmIsForOneTime() throws {
        let now = Date(timeIntervalSince1970: 1_798_142_400)
        let plan = { (json: String) in try AlarmsCapability.plan(Wire.decoder.decode(AlarmsCapability.Wanted.self, from: Data(json.utf8)), now: now) }
        XCTAssertEqual(try plan(#"{"label":"Tea","minutes":4}"#).1.at, now.addingTimeInterval(240))
        XCTAssertEqual(try plan(#"{"label":"Up","time":"07:05","days":["mon","fri"]}"#).0, .relative(.init(time: .init(hour: 7, minute: 5), repeats: .weekly([.monday, .friday]))))
        let next = try XCTUnwrap(plan(#"{"label":"Up","time":"07:05"}"#).1.at)
        XCTAssertTrue(next > now && next <= now.addingTimeInterval(86_400))
        XCTAssertEqual(Calendar.current.dateComponents([.hour, .minute], from: next), DateComponents(hour: 7, minute: 5))
        for wrong in [#"{"label":"a"}"#, #"{"label":"a","minutes":4,"time":"07:00"}"#, #"{"label":"a","minutes":0}"#, #"{"label":"a","minutes":4,"days":["mon"]}"#, #"{"label":"a","at":"2020-01-01T00:00:00Z"}"#, #"{"label":"a","time":"24:00"}"#, #"{"label":"a","time":"07:00","days":["someday"]}"#] {
            XCTAssertThrowsError(try plan(wrong), wrong)
        }
    }

    func testTheTwoKindsOfAlarmPointToEachOther() throws {
        func about(_ definitions: String, _ name: String) throws -> String {
            let tools = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(definitions.utf8)) as? [[String: Any]])
            return try XCTUnwrap(tools.first { $0["name"] as? String == name }?["description"] as? String)
        }
        XCTAssertTrue(try about(AlarmsCapability.definitions, "set_alarm").contains("add_clock_alarm"))
        XCTAssertTrue(try about(ActionsCapability.definitions, "add_clock_alarm").contains("set_alarm"))
    }

    func testTheNextAlarmIsTheOneThatRingsFirst() throws {
        let now = Calendar.current.date(from: DateComponents(year: 2026, month: 12, day: 25, hour: 12))! // a Friday
        func next(_ alarm: AlarmsCapability.Kept) -> DateComponents? { alarm.next(after: now).map { Calendar.current.dateComponents([.day, .hour], from: $0) } }
        XCTAssertEqual(next(.init(id: UUID(), label: "a", time: "07:00", days: ["mon", "fri"])), DateComponents(day: 28, hour: 7))
        XCTAssertEqual(next(.init(id: UUID(), label: "a", time: "13:00", days: ["fri"])), DateComponents(day: 25, hour: 13))
        XCTAssertNil(next(.init(id: UUID(), label: "a", at: now.addingTimeInterval(-1))))
    }

    func testAChangeIsSaidAsOne() throws {
        func said(_ connection: String, _ tool: String, _ about: String?, ok: Bool = true) throws -> String {
            let call = #"{"id":7,"at":"2026-12-23T20:41:18.645Z","connection":"\#(connection)","tool":"\#(tool)","caller":"user_a","agent":null,"ok":\#(ok),"denied":false,"error":null,"detail":"\#(about ?? "")"}"#
            return try Wire.decoder.decode(Call.self, from: Data(call.utf8)).sentence
        }
        let (calendar, reminders) = (CalendarCapability(), RemindersCapability())
        XCTAssertEqual([calendar.name, reminders.name], ["phone-calendar", "phone-reminders"], "the Mac has the plain ones")
        XCTAssertTrue(try said(calendar.name, "create_event", calendar.about(tool: "create_event", arguments: #"{"title":"Dentist"}"#)).hasSuffix(" added “Dentist” to your calendar."))
        XCTAssertTrue(try said(calendar.name, "list_events", calendar.about(tool: "list_events", arguments: "{}")).hasSuffix(" checked your calendar."))
        XCTAssertTrue(try said(reminders.name, "delete_reminder", reminders.about(tool: "delete_reminder", arguments: "{}"), ok: false).contains(" tried to delete a reminder, and it failed."))
    }

    func testDaysAreWholeAndAtMostAMonth() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "America/Los_Angeles")!
        let now = Date(timeIntervalSince1970: 1_798_142_400) // noon on the 24th there
        let span = { try HealthCapability.span(from: $0, to: $1, orBack: $2, now: now, calendar: calendar) }
        XCTAssertEqual(try span(nil, nil, 0).duration, 86_400)
        XCTAssertEqual(try span(nil, nil, 6).duration, 7 * 86_400)
        XCTAssertEqual(try span("2026-11-01", "2026-11-01", 0).duration, 25 * 3600, "the day the clocks change")
        XCTAssertNoThrow(try span("2026-12-01", "2026-12-31", 0))
        for (from, to) in [("2026-11-30", "2026-12-31"), ("2026-12-24", "2026-12-23"), ("yesterday", "2026-12-24")] { XCTAssertThrowsError(try span(from, to, 0), from) }
    }

    func testANightKeptTwiceIsCountedOnce() {
        let at = { (h: Double) in Date(timeIntervalSince1970: h * 3600) }
        let night = DateInterval(start: at(18), end: at(42))
        let watch = [DateInterval(start: at(23), end: at(26)), DateInterval(start: at(26.5), end: at(30))], phone = [DateInterval(start: at(22), end: at(30))]
        XCTAssertEqual(HealthCapability.covered(watch, in: night), 6.5 * 3600)
        XCTAssertEqual(HealthCapability.covered(watch + phone, in: night), 8 * 3600)
    }

    func testAUseIsSaidInWords() throws {
        let call = #"{"id":1,"at":"2026-12-24T12:00:00Z","connection":"location","tool":"current_location","agent":"https://claude.ai/oauth/claude-code-client-metadata","ok":true,"denied":false,"error":null,"detail":"where this phone is"}"#
        XCTAssertEqual(try Wire.decoder.decode(Call.self, from: Data(call.utf8)).sentence, "claude.ai checked where this phone is.")
    }

    func testWithoutPermissionItOffersNothing() async {
        XCTAssertThrowsError(try LocationCapability().tools())
        do { _ = try await LocationCapability().call(tool: "current_location", arguments: "{}"); XCTFail("ran without being allowed") } catch {}
    }
}
