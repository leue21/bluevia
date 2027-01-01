import BlueviaFFI
import XCTest
@testable import BlueBud

final class EarbudSettingsTests: XCTestCase {
    @MainActor
    func testControlsRequireOpenSessionAndIndependentFeatures() async {
        let session = DeviceSession(info: SessionInfo(
            id: 1, entry: DeviceEntry(id: "one", name: nil, transport: .classic, connected: true,
                                      supported: true, rssi: nil, driver: "opo"),
            automatic: false, replaces: nil, phase: .open, reason: nil, batteryError: nil, noiseError: nil))
        var state = State(link: .open, closedReason: nil, driver: "opo", features: [.noise],
                            model: nil, firmware: nil, battery: nil, noise: nil)
        session.update(state)
        XCTAssertFalse(session.offersEqualizer)
        XCTAssertFalse(session.offersGestures)
        state.features = [.battery, .noiseStatus]
        session.update(state)
        XCTAssertFalse(session.offersNoise)
        XCTAssertFalse(session.offersEqualizer)
        XCTAssertFalse(session.offersGestures)
        state.features = [.equalizer, .gestures]
        session.update(state)
        XCTAssertTrue(session.offersEqualizer)
        XCTAssertTrue(session.offersGestures)
        state.link = .closed
        session.update(state)
        XCTAssertFalse(session.offersEqualizer)
        XCTAssertFalse(session.offersGestures)
    }

    @MainActor
    func testAssignmentsPairSidesAndSeparateCalls() async {
        let items = [
            Gesture(side: "right", context: "in a call", gesture: "double tap",
                    action: "reject/end call", codes: Data([2, 6, 2, 28])),
            Gesture(side: "right", context: "not in a call", gesture: "double tap",
                    action: "next song", codes: Data([2, 1, 2, 6])),
            Gesture(side: "left", context: "not in a call", gesture: "double tap",
                    action: "previous song", codes: Data([1, 1, 2, 5]))
        ]
        XCTAssertEqual(GestureTable.rows(items), [
            .init(context: "Media", title: "Double tap", left: "Previous track", right: "Next track"),
            .init(context: "Calls", title: "Double tap", left: nil, right: "Reject / end")
        ])
    }
}
