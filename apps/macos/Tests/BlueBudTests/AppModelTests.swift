import BlueviaFFI
import XCTest
@testable import BlueBud

/// Counts polls, each of which takes longer than the delay after an event.
private final class SlowManager: DeviceManager, @unchecked Sendable {
    @MainActor var polls = 0
    override func overview() -> Overview {
        Overview(groups: [], sessions: [], preferences: ManagerPreferences(remembered: [], associations: []))
    }
    override func poll() async throws {
        await MainActor.run { polls += 1 }
        try await Task.sleep(nanoseconds: 400_000_000)
    }
}

private final class SlowBluevia: Bluevia, @unchecked Sendable {
    let slow = SlowManager(noHandle: .init())
    override func manager(preferences: ManagerPreferences, listener: ManagerListener,
                          retryDelayMs: UInt64?) -> DeviceManager { slow }
}

/// The coordinator against the in-memory backend: an advertising sensor (85 %) and held
/// earbuds (62 %, all controls) and headphones (18 %). The opening rules themselves are
/// tested in Rust (`bluevia-device::manager`).
@MainActor
final class AppModelTests: XCTestCase {
    private var suite = ""
    private var defaults: UserDefaults!

    override func setUp() async throws {
        suite = "BlueBudTests-\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suite)
    }

    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: suite)
    }

    private func model(_ bluevia: Bluevia? = nil) throws -> AppModel {
        AppModel(bluevia: try bluevia ?? Bluevia.mock(), isMock: true, defaults: defaults, notifications: nil)
    }

    private func group(_ id: String, in model: AppModel) throws -> DeviceGroup {
        try XCTUnwrap(model.groups.first { $0.primary.id == id })
    }

    private func wait(_ what: String, until condition: () -> Bool) async throws {
        for _ in 0..<200 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTFail("timed out: \(what)")
    }

    private func level(_ id: String, in model: AppModel) -> UInt8? {
        model.groups.first { $0.primary.id == id }.flatMap(model.reading(for:))?.percent
    }

    func testSeveralDevicesStayOpenAndCloseIndependently() async throws {
        let model = try model()
        await model.refresh()
        XCTAssertEqual(model.groups.count, 3)
        for id in ["mock:battery", "mock:earbuds", "mock:headphones"] {
            model.open(try group(id, in: model).primary)
        }
        XCTAssertEqual(model.sessions.count, 3)
        try await wait("all readings") {
            self.level("mock:battery", in: model) == 85 && self.level("mock:earbuds", in: model) == 62
                && self.level("mock:headphones", in: model) == 18
        }
        // The menu bar shows the connected device that runs out first.
        XCTAssertEqual(model.menu.battery?.percent, 18)

        let headphones = try XCTUnwrap(model.session(in: group("mock:headphones", in: model)))
        model.close(headphones)
        XCTAssertEqual(model.sessions.count, 2)
        XCTAssertEqual(model.menu.battery?.percent, 62)
        // Closing by hand is not undone while the device stays connected.
        await model.pollHeld()
        XCTAssertEqual(model.sessions.count, 2)
    }

    func testOpeningTwiceKeepsOneSession() async throws {
        let model = try model()
        await model.pollHeld()
        let entry = try group("mock:earbuds", in: model).primary
        model.open(entry)
        let session = try XCTUnwrap(model.sessions.first)
        model.toggle(session)
        XCTAssertFalse(session.expanded)
        model.open(entry)
        XCTAssertEqual(model.sessions.count, 1)
        XCTAssertTrue(model.sessions.first === session)
        XCTAssertTrue(session.expanded)
    }

    func testEveryRememberedConnectedDeviceOpensAutomatically() async throws {
        let first = try model()
        await first.pollHeld()
        for group in first.groups { first.open(group.primary) }
        try await wait("answers") { first.preferences.associations.count == 2 }
        XCTAssertEqual(first.preferences.remembered.count, 2)
        for session in first.sessions { first.close(session) }

        let second = try model()
        await second.pollHeld()
        XCTAssertEqual(second.sessions.count, 2)
        XCTAssertEqual(second.sessions.filter(\.expanded).count, 1, "only the first one unfolds")
        try await wait("both readings") {
            self.level("mock:earbuds", in: second) == 62 && self.level("mock:headphones", in: second) == 18
        }
        await second.pollHeld()
        XCTAssertEqual(second.sessions.count, 2)
    }

    func testForgettingADeviceStopsAutomaticOpening() async throws {
        let first = try model()
        await first.pollHeld()
        let group = try group("mock:earbuds", in: first)
        first.open(group.primary)
        first.setRemembered(group, false)
        XCTAssertEqual(first.sessions.count, 1)
        let second = try model()
        await second.pollHeld()
        XCTAssertTrue(second.sessions.isEmpty)
    }

    func testAFailedDeviceCanBeRetriedWithoutDisturbingOthers() async throws {
        let model = try model()
        await model.pollHeld()
        model.open(try group("mock:earbuds", in: model).primary)
        // Not part of the backend, so looking for it ends with an error.
        model.open(DeviceEntry(id: "absent", name: nil, transport: .ble, connected: false,
                               supported: true, rssi: nil, driver: nil))
        try await wait("failure") { model.sessions.map(\.failed) == [false, true] }
        XCTAssertNotNil(model.sessions[1].notice)
        try await wait("reading") { self.level("mock:earbuds", in: model) == 62 }
    }

    func testALinkThatKeepsDroppingIsNotReopenedForever() async throws {
        let bluevia = try Bluevia.mock()
        let simulator = try XCTUnwrap(bluevia.simulator())
        let model = try model(bluevia)
        await model.pollHeld()
        model.open(try group("mock:earbuds", in: model).primary)
        try XCTUnwrap(model.sessions.first).expanded = false
        var reopened = 0
        for _ in 0..<6 {
            guard let session = model.sessions.first else { break }
            try await wait("open") { session.state?.battery != nil }
            simulator.dropLink()
            try await wait("drop") { session.info.phase == .dropped }
            XCTAssertTrue(session.batteryParts.isEmpty)
            await model.pollHeld()
            // Every attempt is a new session, folded like the one before.
            if let next = model.sessions.first {
                XCTAssertFalse(next === session)
                XCTAssertFalse(next.expanded)
                reopened += 1
            }
        }
        XCTAssertTrue(model.sessions.isEmpty)
        XCTAssertEqual(reopened, 2)
        // Opening by hand starts over.
        model.open(try group("mock:earbuds", in: model).primary)
        XCTAssertEqual(model.sessions.count, 1)
    }

    func testTryingAgainDoesNotRememberTheDevice() async throws {
        let model = try model()
        await model.pollHeld()
        model.open(try group("mock:earbuds", in: model).primary, remember: false)
        XCTAssertEqual(model.sessions.count, 1)
        XCTAssertTrue(model.preferences.remembered.isEmpty)
    }

    func testAFailedAutomaticOpenIsRetriedAFewTimes() async throws {
        defaults.set([deviceEndpointKey(transport: .ble, id: "mock:earbuds")], forKey: "rememberedDeviceGroups.v1")
        let bluevia = try Bluevia.mock()
        // Holding the device makes every attempt fail as busy.
        let blocker = try await bluevia.open(id: "mock:earbuds", transport: .ble)
        let model = AppModel(bluevia: bluevia, isMock: true, defaults: defaults, notifications: nil, retryDelay: 0)
        var attempts: [DeviceSession] = []
        for _ in 0..<6 {
            await model.pollHeld()
            let session = try XCTUnwrap(model.sessions.first)
            try await wait("failure") { session.failed }
            if !attempts.contains(where: { $0 === session }) { attempts.append(session) }
        }
        XCTAssertEqual(attempts.count, 3)
        XCTAssertEqual(model.sessions.count, 1, "the last failure stays visible")
        // By hand it works once the device is free.
        blocker.close()
        try await wait("free") { blocker.state().link == .closed }
        model.open(attempts[2].entry, remember: false)
        try await wait("reading") { self.level("mock:earbuds", in: model) == 62 }
    }

    func testControlsFollowTheEarbudsWhileAnotherDeviceStaysUntouched() async throws {
        let bluevia = try Bluevia.mock()
        let simulator = try XCTUnwrap(bluevia.simulator())
        let model = try model(bluevia)
        await model.pollHeld()
        for group in model.groups { model.open(group.primary) }
        let earbuds = try XCTUnwrap(model.session(in: group("mock:earbuds", in: model)))
        let headphones = try XCTUnwrap(model.session(in: group("mock:headphones", in: model)))
        try await wait("first readings") { earbuds.state?.noise?.value.mode == .off && headphones.state?.battery != nil }
        XCTAssertTrue(earbuds.offersNoise && earbuds.offersEqualizer && earbuds.offersGestures)
        XCTAssertFalse(headphones.offersNoise || headphones.offersGestures)

        await earbuds.setNoise(.transparency)
        XCTAssertNil(earbuds.notice)
        try await wait("set") { earbuds.state?.noise?.value.mode == .transparency }
        simulator.press()
        try await wait("press") { earbuds.state?.noise?.value.mode == .off }
        await earbuds.loadSetting(.equalizer(.preset(index: 2)))
        XCTAssertEqual(earbuds.equalizer?.current, 2)
        await earbuds.loadSetting(.gestures)
        XCTAssertEqual(earbuds.gestures?.count, 4)

        simulator.setBattery(left: 30, right: 35, charging: true)
        try await wait("battery") { self.level("mock:earbuds", in: model) == 30 }
        XCTAssertEqual(level("mock:headphones", in: model), 18)
    }

    func testAnEventLooksForDevicesWithoutWaitingForTheInterval() async throws {
        let model = try model()
        for _ in 0..<5 { model.pollSoon() }
        XCTAssertTrue(model.groups.isEmpty)
        try await wait("devices") { model.groups.count == 2 }
    }

    func testAnEventDuringAPollCausesAnotherLook() async throws {
        let bluevia = SlowBluevia(noHandle: .init())
        let model = AppModel(bluevia: bluevia, isMock: true, defaults: defaults, notifications: nil)
        let periodic = Task { await model.pollHeld() }
        try await wait("first look") { bluevia.slow.polls == 1 }
        model.pollSoon()
        try await wait("second look") { bluevia.slow.polls == 2 }
        await periodic.value
    }
}
