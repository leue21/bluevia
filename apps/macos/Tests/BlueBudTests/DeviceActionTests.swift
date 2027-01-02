import BlueviaFFI
import XCTest
@testable import BlueBud

/// The actions behind the keyboard shortcut and Apple's Shortcuts, against the in-memory
/// earbuds (62 %, noise control) and headphones (18 %, battery only).
@MainActor
final class DeviceActionTests: XCTestCase {
    private var suite = ""
    private var defaults: UserDefaults!
    private var model: AppModel!
    private var bluevia: Bluevia!

    override func setUp() async throws {
        suite = "BlueBudTests-\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suite)
        bluevia = try Bluevia.mock()
        model = AppModel(bluevia: bluevia, isMock: true, defaults: defaults, notifications: nil)
    }

    override func tearDown() async throws {
        model = nil
        defaults.removePersistentDomain(forName: suite)
    }

    private func id(_ entry: String) throws -> String {
        try XCTUnwrap(model.groups.first { $0.primary.id == entry }).id
    }

    private func assertFails(_ expected: DeviceActionError, _ action: () async throws -> Void) async {
        do {
            try await action()
            XCTFail("expected \(expected)")
        } catch {
            XCTAssertEqual(error as? DeviceActionError, expected)
        }
    }

    private func mode() -> NoiseMode? {
        model.sessions.first { $0.offersNoise }?.state?.noise?.value.mode
    }

    func testSettingNoiseOpensTheDeviceWithoutRememberingOrUnfoldingIt() async throws {
        await model.pollHeld()
        _ = try await model.setNoise(.transparency, on: id("mock:earbuds"))
        XCTAssertEqual(mode(), .transparency)
        XCTAssertTrue(model.preferences.remembered.isEmpty)
        XCTAssertEqual(model.sessions.map(\.expanded), [false])
        XCTAssertNil(model.focused)
    }

    func testTheShortcutGoesThroughAllModes() async throws {
        await model.pollHeld()
        // The headphones without noise control were opened last, but cannot switch.
        for entry in ["mock:earbuds", "mock:headphones"] {
            model.open(try XCTUnwrap(model.groups.first { $0.primary.id == entry }).primary)
        }
        for _ in 0..<200 where mode() == nil { try await Task.sleep(nanoseconds: 10_000_000) }
        XCTAssertEqual(mode(), .off)
        for expected in [NoiseMode.on, .transparency, .off] {
            try await model.switchNoise()
            XCTAssertEqual(mode(), expected)
        }
    }

    func testBatteryOfAGivenDeviceAndOfTheOneInUse() async throws {
        await model.pollHeld()
        let headphones = try await model.battery(of: id("mock:headphones"))
        XCTAssertEqual(headphones.reading.percent, 18)
        model.open(try XCTUnwrap(model.groups.first { $0.primary.id == "mock:earbuds" }).primary)
        _ = try await model.battery(of: id("mock:earbuds"))
        let inUse = try await model.battery()
        XCTAssertEqual(inUse.reading.percent, 62, "opened last by hand")
    }

    func testFailuresSayWhy() async throws {
        await model.pollHeld()
        let headphones = try XCTUnwrap(model.groups.first { $0.primary.id == "mock:headphones" })
        await assertFails(.unknownDevice) { _ = try await self.model.setNoise(.on, on: "gone") }
        await assertFails(.noNoiseControl(headphones.label)) {
            _ = try await self.model.setNoise(.on, on: headphones.id, timeout: 2)
        }
        // Already connected: nothing to do.
        let connected = try await model.connect(headphones.id)
        XCTAssertEqual(connected, headphones.label)
        await model.refresh()
        let sensor = try XCTUnwrap(model.groups.first { $0.primary.id == "mock:battery" })
        await assertFails(.notConnected(sensor.label)) { _ = try await self.model.battery(of: sensor.id) }
        await assertFails(.connectInSettings(sensor.label)) { _ = try await self.model.connect(sensor.id) }
        XCTAssertFalse(model.knownGroups.contains(sensor), "a passing BLE device is not offered")
    }

    func testWithoutDevicesNothingIsConnected() async throws {
        let empty = AppModel(bluevia: nil, isMock: true, defaults: defaults, notifications: nil)
        await assertFails(.nothingConnected) { try await empty.switchNoise() }
    }
}
