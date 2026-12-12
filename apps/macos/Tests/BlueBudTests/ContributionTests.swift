import BlueviaFFI
import XCTest
@testable import BlueBud

final class ContributionTests: XCTestCase {
    func testCatalogSummaryShowsReportedFirmware() {
        let snapshot = #"{"devices":[{"catalog_tests":[{"status":"hardware-tested","firmware":"2.5.1"}]}]}"#
        XCTAssertEqual(Contribution.catalogSummary(snapshot), "Hardware Tested · firmware 2.5.1")
        XCTAssertEqual(Contribution.catalogSummary("{}"), "No matching compatibility report")
    }

    func testPrivateNamesAndIdentifiersStayOutOfTheReviewedFile() throws {
        let entry = DeviceEntry(id: "00-11-22-33-44-55", name: "Private name",
                                transport: .classic, connected: true, supported: true,
                                rssi: -76, driver: "headset")
        let snapshot = diagnosticReport(entry: entry, mock: false, batteryReading: true, volumeControl: nil)
        let data = try Contribution.data(snapshot: snapshot, answers: [.battery: .works, .volume: .failed])
        let text = String(decoding: data, as: UTF8.self)
        for value in [entry.id, "Private name", "-76", "rssi"] {
            XCTAssertFalse(text.contains(value))
        }
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let answers = try XCTUnwrap(json["observations"] as? [String: String])
        XCTAssertEqual(answers.count, 6)
        XCTAssertEqual(answers["battery"], "works")
        XCTAssertEqual(answers["volume"], "does_not_work")
        XCTAssertEqual(answers["shared_audio"], "not_tested")
        XCTAssertEqual(Contribution.reportURL.query, "template=compatibility.yml")
    }

    func testCatalogHistoryNeverPrefillsMyAnswers() throws {
        let entry = DeviceEntry(id: "private", name: "Sony WH-1000XM5", transport: .classic,
                                connected: false, supported: true, rssi: nil, driver: "sony")
        let snapshot = diagnosticReport(entry: entry, mock: true, batteryReading: nil, volumeControl: nil)
        let data = try Contribution.data(snapshot: snapshot, answers: [:])
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let answers = try XCTUnwrap(json["observations"] as? [String: String])
        XCTAssertEqual(Set(answers.values), ["not_tested"])
        XCTAssertEqual(json["source"] as? String, "mock")
        let devices = try XCTUnwrap(json["devices"] as? [[String: Any]])
        XCTAssertEqual(devices.first?["model"] as? String, "WH-1000XM5")
        XCTAssertThrowsError(try Contribution.data(snapshot: "[]", answers: [:]))
    }
}
