import BlueviaFFI
import XCTest
@testable import BlueBud

final class BatteryReadingTests: XCTestCase {
    private func part(_ name: String, _ percent: UInt8, known: Bool = true, charging: Bool = false) -> BatteryPart {
        BatteryPart(name: name, percent: percent, charging: charging, known: known,
                    lastKnownPercent: nil, lastKnownAtMs: nil)
    }

    func testRowUsesLowestKnownBudAndExcludesCase() {
        let parts = [part("left", 80), part("right", 35), part("case", 5)]
        let reading = BatteryReading(parts: parts, fallback: 90)
        XCTAssertEqual(reading?.percent, 35)
        XCTAssertEqual(reading?.symbol, "battery.25")
        XCTAssertEqual(BatteryReading(parts: [part("left", 0, known: false)], fallback: 90)?.percent, 90)
        XCTAssertNil(BatteryReading(parts: [part("case", 50)], fallback: nil))
        XCTAssertNil(BatteryReading(parts: [], fallback: 255))
    }

    func testLowBatteryAlertIsPerDeviceAndResetsAfterRecoveryOrDisconnect() throws {
        var alerts = LowBatteryAlerts()
        let charging = try XCTUnwrap(BatteryReading(part: part("case", 9, charging: true)))
        XCTAssertEqual(charging.symbol, "battery.100.bolt")
        XCTAssertFalse(alerts.shouldNotify("a", charging))
        let low = try XCTUnwrap(BatteryReading(parts: [], fallback: 19))
        let normal = try XCTUnwrap(BatteryReading(parts: [], fallback: 20))
        XCTAssertTrue(alerts.shouldNotify("a", low))
        XCTAssertFalse(alerts.shouldNotify("a", low))
        XCTAssertTrue(alerts.shouldNotify("b", low))
        XCTAssertFalse(alerts.shouldNotify("a", normal))
        XCTAssertTrue(alerts.shouldNotify("a", low))
        alerts.retain(["a"])
        XCTAssertFalse(alerts.shouldNotify("a", low))
        XCTAssertTrue(alerts.shouldNotify("b", low))
    }
}
