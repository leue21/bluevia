import XCTest
@testable import BlueBud

final class MenuBarIconTests: XCTestCase {
    @MainActor
    func testBatteryDigitsKeepTheStatusItemWidthStable() async {
        let idle = MenuBarIcon.image(connected: false, battery: nil)
        let full = MenuBarIcon.image(connected: true, battery: "100%")
        let charging = MenuBarIcon.image(connected: true, battery: "100%", charging: true)
        XCTAssertEqual(charging.size, full.size)
        XCTAssertEqual(charging.accessibilityDescription, "BlueBud, 100%, charging")
        XCTAssertNotNil(charging.tiffRepresentation)
        XCTAssertTrue(idle.isTemplate)
        XCTAssertTrue(full.isTemplate)
        XCTAssertEqual(idle.size.height, full.size.height)
        XCTAssertEqual(idle.size, MenuBarIcon.image(connected: true, battery: nil).size)
        for title in ["9%", "90%"] {
            let icon = MenuBarIcon.image(connected: true, battery: title)
            XCTAssertEqual(icon.size, full.size)
            XCTAssertEqual(icon.accessibilityDescription, "BlueBud, \(title)")
        }
    }
}
