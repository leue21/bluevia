import BlueviaFFI
import XCTest
@testable import BlueBud

final class DeviceNotificationTests: XCTestCase {
    private func group(connected: Bool = true, driver: String? = "sony",
                       id: String = "test-headphones") -> DeviceGroup {
        DeviceGroup.grouped([DeviceEntry(
            id: id, name: "WH-1000XM5",
            transport: driver == nil ? .ble : .classic,
            connected: connected, supported: true, rssi: nil, driver: driver)])[0]
    }

    private func state(_ mode: NoiseMode? = nil, parts: [BatteryPart]? = nil,
                       link: LinkState = .open, origin: ValueOrigin = .reply) -> State {
        State(link: link, closedReason: nil, driver: "sony", features: [.battery, .noise],
              model: "WH-1000XM5", firmware: nil,
              battery: parts.map { TimedBattery(value: Battery(protocol: "sony", parts: $0),
                                                origin: origin, atMs: 1) },
              noise: mode.map { TimedNoise(value: Noise(mode: $0, description: "reported"),
                                           origin: origin, atMs: 1) })
    }

    private func part(_ name: String, _ percent: UInt8, known: Bool = true) -> BatteryPart {
        BatteryPart(name: name, percent: percent, charging: false, known: known,
                    lastKnownPercent: nil, lastKnownAtMs: nil)
    }

    func testConnectionEdgeAppearsOnceAndFeatureRepliesOnlyFillItIn() {
        var policy = DeviceNotificationPolicy()
        XCTAssertTrue(policy.connections([]).isEmpty)
        let connected = policy.connections([group()])
        XCTAssertEqual(connected.count, 1)
        XCTAssertEqual(connected[0].reason, .connected)
        XCTAssertNil(connected[0].batteryPercent)
        XCTAssertTrue(policy.connections([group()]).isEmpty)
        XCTAssertNil(policy.state(state(.on, parts: [part("battery", 58)]), group: group()))
        let filled = DeviceNotificationPolicy.snapshot(
            group: group(), state: state(.on, parts: [part("battery", 58)]), reason: .connected)
        XCTAssertEqual(filled.batteryPercent, 58)
        XCTAssertEqual(filled.subtitle, "Noise Cancellation")
    }

    func testStartupSnapshotAndNearbyOrUnknownDevicesDoNotGenerateConnectionAlerts() {
        var policy = DeviceNotificationPolicy()
        XCTAssertTrue(policy.connections([group()]).isEmpty)
        XCTAssertTrue(policy.connections([group()]).isEmpty)
        XCTAssertTrue(policy.connections([]).isEmpty)
        XCTAssertTrue(policy.connections([group(connected: false)]).isEmpty)
        XCTAssertTrue(policy.connections([group(driver: nil)]).isEmpty)
    }

    func testGenericHeadsetConnectionIsAnnouncedOnce() {
        var policy = DeviceNotificationPolicy()
        _ = policy.connections([])
        let headset = group(driver: "headset")
        XCTAssertEqual(policy.connections([headset]).first?.reason, .connected)
        XCTAssertTrue(policy.connections([headset]).isEmpty)
    }

    func testInitialNoiseIsConnectionStateAndDuplicatePushesAreSilent() {
        var policy = DeviceNotificationPolicy()
        XCTAssertNil(policy.state(state(link: .opening), group: group()))
        XCTAssertNil(policy.state(state(), group: group()))
        XCTAssertEqual(policy.state(state(.on), group: group())?.reason, .connected)
        XCTAssertNil(policy.state(state(.on, origin: .report), group: group()))
        let changed = policy.state(state(.transparency, origin: .report), group: group())
        XCTAssertEqual(changed?.reason, .noiseChanged)
        XCTAssertEqual(changed?.subtitle, "Transparency")
        XCTAssertNil(policy.state(state(.transparency, origin: .report), group: group()))
        XCTAssertEqual(policy.state(state(.off), group: group())?.subtitle, "Noise Control Off")
    }

    func testReconnectNotifiesAgainWithoutCallingItsInitialModeAChange() {
        var policy = DeviceNotificationPolicy()
        _ = policy.connections([])
        _ = policy.connections([group()])
        _ = policy.state(state(.on), group: group())
        XCTAssertNil(policy.state(state(.off, link: .closed), group: group()))
        policy.disconnected(group().id)
        XCTAssertEqual(policy.state(state(.off), group: group())?.reason, .connected)
        XCTAssertNil(policy.state(state(.off, origin: .report), group: group()))
        _ = policy.connections([])
        XCTAssertEqual(policy.connections([group()]).count, 1)
    }

    func testANewSessionDoesNotCompareItsModeWithThePreviousOne() {
        var policy = DeviceNotificationPolicy()
        _ = policy.state(state(.on), group: group())
        policy.endSession(group().id)
        XCTAssertNil(policy.state(state(.off), group: group()))
        XCTAssertEqual(policy.state(state(.on), group: group())?.reason, .noiseChanged)
    }

    func testOpenDevicesKeepSeparateModes() {
        var policy = DeviceNotificationPolicy()
        let second = group(id: "second-headphones")
        XCTAssertEqual(policy.state(state(.on), group: group())?.reason, .connected)
        XCTAssertEqual(policy.state(state(.off), group: second)?.reason, .connected)
        // Interleaved reports of unchanged modes are not changes.
        XCTAssertNil(policy.state(state(.on), group: group()))
        XCTAssertNil(policy.state(state(.off), group: second))
        policy.disconnected(second.id)
        XCTAssertEqual(policy.state(state(.transparency), group: group())?.reason, .noiseChanged)
    }

    func testSimultaneousNotificationsWaitForEachOther() {
        func note(_ id: String, _ battery: Int? = nil,
                  _ reason: DeviceNotification.Reason = .connected) -> DeviceNotification {
            DeviceNotification(deviceID: id, name: id, subtitle: "", symbol: "earbuds",
                               batteryPercent: battery, reason: reason)
        }
        var queue = DeviceNotificationQueue()
        XCTAssertTrue(queue.add(note("a")))
        XCTAssertFalse(queue.add(note("b")))
        XCTAssertFalse(queue.add(note("b", 10, .lowBattery)))
        // The device on screen is updated in place, a waiting one before it is shown.
        XCTAssertTrue(queue.add(note("a", nil, .noiseChanged)))
        XCTAssertFalse(queue.refresh(note("b", 70)))
        XCTAssertTrue(queue.refresh(note("a", 50)))
        XCTAssertFalse(queue.refresh(note("a", 50)))
        XCTAssertEqual(queue.current, note("a", 50, .noiseChanged))
        XCTAssertEqual(queue.next(), note("b", 70))
        XCTAssertEqual(queue.next(), note("b", 10, .lowBattery))
        XCTAssertNil(queue.next())
        XCTAssertTrue(queue.add(note("c")))
    }

    func testBatteryRingUsesLowestKnownEarphoneLevelAndExcludesTheCase() {
        let snapshot = DeviceNotificationPolicy.snapshot(
            group: group(), state: state(parts: [part("left", 82), part("right", 64),
                                                part("case", 0), part("battery", 0, known: false)]),
            reason: .connected)
        XCTAssertEqual(snapshot.batteryPercent, 64)
        let unknown = DeviceNotificationPolicy.snapshot(
            group: group(), state: state(parts: [part("case", 100), part("left", 0, known: false)]),
            reason: .connected)
        XCTAssertNil(unknown.batteryPercent)
        let empty = DeviceNotificationPolicy.snapshot(
            group: group(), state: state(parts: [part("battery", 0)]), reason: .connected)
        XCTAssertEqual(empty.batteryPercent, 0)
    }

    func testAnOpenControlSessionDoesNotReannounceAfterAnEmptyOSListing() {
        var policy = DeviceNotificationPolicy()
        _ = policy.connections([])
        XCTAssertEqual(policy.state(state(.on), group: group())?.reason, .connected)
        _ = policy.connections([])
        XCTAssertNil(policy.state(state(.on, parts: [part("battery", 57)]), group: group()))
        XCTAssertEqual(policy.state(state(.off), group: group())?.reason, .noiseChanged)
    }
}
