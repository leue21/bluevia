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

    func testChargingIsIndependentOfWhichBudHasTheLowestLevel() throws {
        let left = part("left", 90, charging: true)
        let right = part("right", 15)
        let mixed = try XCTUnwrap(BatteryReading(parts: [left, right], fallback: nil))
        XCTAssertEqual(mixed.percent, 15)
        XCTAssertTrue(mixed.charging)
        XCTAssertEqual(mixed.drainingPercent, 15)
        var alerts = LowBatteryAlerts()
        XCTAssertTrue(alerts.shouldNotify("pair", mixed))
        let docked = try XCTUnwrap(BatteryReading(parts: [
            part("left", 5, charging: true), part("right", 80)
        ], fallback: nil))
        XCTAssertTrue(docked.charging)
        XCTAssertFalse(alerts.shouldNotify("other", docked))
    }

    func testOnlyReportedBudChargingChangesTheSummary() throws {
        let outside = [part("left", 100), part("right", 100), part("case", 70, charging: true)]
        let inside = [part("left", 100, charging: true), part("right", 100, charging: true)]
        XCTAssertFalse(try XCTUnwrap(BatteryReading(parts: outside, fallback: nil)).charging)
        let charging = try XCTUnwrap(BatteryReading(parts: inside, fallback: nil))
        XCTAssertTrue(charging.charging)
        XCTAssertNil(charging.drainingPercent)
        XCTAssertFalse(try XCTUnwrap(BatteryReading(parts: [], fallback: 100)).charging)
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
