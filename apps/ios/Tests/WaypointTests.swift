import XCTest

final class PhoneTests: XCTestCase {
    func testTheToolsAreValidDefinitions() throws {
        let tools = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(LocationCapability.definitions.utf8)) as? [[String: Any]])
        XCTAssertEqual(tools.compactMap { $0["name"] as? String }, ["current_location"])
        XCTAssertEqual((tools[0]["annotations"] as? [String: Any])?["readOnlyHint"] as? Bool, true)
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
