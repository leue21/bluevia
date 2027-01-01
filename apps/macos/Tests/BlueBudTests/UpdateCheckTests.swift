import XCTest
@testable import BlueBud

final class UpdateCheckTests: XCTestCase {
    func testComparesNumericComponents() {
        XCTAssertTrue(UpdateCheck.isNewer("0.10.0", than: "0.9.2"))
        XCTAssertTrue(UpdateCheck.isNewer("1.0", than: "0.99.99"))
        XCTAssertTrue(UpdateCheck.isNewer("0.4.1", than: "0.4"))
        XCTAssertFalse(UpdateCheck.isNewer("0.4.0", than: "0.4"))
        XCTAssertFalse(UpdateCheck.isNewer("0.4.0", than: "0.4.0"))
        XCTAssertFalse(UpdateCheck.isNewer("0.3.9", than: "0.4.0"))
        XCTAssertFalse(UpdateCheck.isNewer("0.4.0-beta.1", than: "0.4.0"))
    }

    func testDecodesGitHubReleaseAndStripsTagPrefix() throws {
        let json = #"{"tag_name":"v0.5.0","html_url":"https://github.com/leue21/bluevia/releases/tag/v0.5.0","name":"x"}"#
        let release = try JSONDecoder().decode(Release.self, from: Data(json.utf8))
        XCTAssertEqual(release.version, "0.5.0")
        XCTAssertEqual(UpdateCheck.outcome(current: "0.4.0", latest: release),
                       .available(current: "0.4.0", release: release))
        XCTAssertEqual(UpdateCheck.outcome(current: "0.5.0", latest: release), .upToDate(current: "0.5.0"))
    }
}
