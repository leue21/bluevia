import BlueviaFFI
import XCTest
@testable import BlueBud

/// Answers like an open device; its state is pushed by the test.
private final class FakeDevice: DeviceProtocol, @unchecked Sendable {
    var level: UInt8 = 80
    var failure: BlueviaError?

    func battery() async throws -> Battery {
        if let failure { throw failure }
        return Battery(protocol: "opo", parts: [])
    }
    func noise(set: NoiseMode?) async throws -> NoiseChange {
        if let failure { throw failure }
        return NoiseChange(previous: nil, current: Noise(mode: set ?? .off, description: ""), changed: set != nil)
    }
    func equalizer(set: UInt8?) async throws -> Equalizer { Equalizer(current: set ?? 0, presets: ["A", "B"]) }
    func gestures() async throws -> [Gesture] { [] }
    func close() {}
    func nowMs() -> UInt64 { 0 }
    func state() -> State { openState(level) }
    func subscribe(listener: StateListener) {}
}

private func openState(_ level: UInt8, at: UInt64 = 1, link: LinkState = .open, reason: String? = nil) -> State {
    let part = BatteryPart(name: "left", percent: level, charging: false, known: true,
                           lastKnownPercent: nil, lastKnownAtMs: nil)
    return State(link: link, closedReason: reason, driver: "opo", features: [.battery, .noise, .equalizer],
                 model: nil, firmware: nil,
                 battery: TimedBattery(value: Battery(protocol: "opo", parts: [part]), origin: .reply, atMs: at),
                 noise: nil)
}

@MainActor
final class DeviceSessionTests: XCTestCase {
    private func session(_ id: String = "one") -> DeviceSession {
        DeviceSession(info: info(id))
    }

    private func info(_ id: String = "one", _ phase: SessionPhase = .open, reason: String? = nil,
                      noiseError: String? = nil) -> SessionInfo {
        SessionInfo(id: 1, entry: DeviceEntry(id: id, name: id, transport: .classic, connected: true,
                                              supported: true, rssi: nil, driver: "opo"),
                    automatic: false, replaces: nil, phase: phase, reason: reason,
                    batteryError: "no reply", noiseError: noiseError)
    }

    func testRepeatedReadingsDoNotPublish() {
        let session = session()
        var changes = 0
        session.onChange = { _ in changes += 1 }
        session.update(openState(80, at: 1))
        session.update(openState(80, at: 5000))
        XCTAssertEqual(changes, 1)
        session.update(openState(79, at: 10000))
        XCTAssertEqual(changes, 2)
        XCTAssertEqual(session.batteryParts.first?.percent, 79)
    }

    func testADroppedLinkClearsValuesAndAFailedOneSaysWhy() {
        let session = session()
        session.update(openState(80))
        session.update(openState(80, link: .closed))
        session.update(info("one", .dropped))
        XCTAssertFalse(session.failed)
        XCTAssertTrue(session.batteryParts.isEmpty)
        session.update(info("one", .failed, reason: "no channel"))
        XCTAssertTrue(session.failed)
        XCTAssertEqual(session.notice, "no channel")
    }

    func testAClosedSessionIgnoresLateReports() {
        let session = session()
        session.attach(FakeDevice())
        session.update(openState(80))
        session.close()
        session.update(openState(10))
        XCTAssertEqual(session.batteryParts.first?.percent, 80)
        XCTAssertFalse(session.attached)
    }

    func testRequestsAffectOnlyTheirOwnDevice() async {
        let (first, second) = (session("one"), session("two"))
        let (good, bad) = (FakeDevice(), FakeDevice())
        bad.failure = .Failed(kind: .timeout, message: "no reply")
        first.attach(good)
        second.attach(bad)
        XCTAssertEqual(second.notice, "Battery: no reply")
        first.update(openState(80))
        second.update(openState(40))
        await first.loadSetting(.equalizer(1))
        XCTAssertEqual(first.equalizer?.current, 1)
        XCTAssertNil(second.equalizer)
        XCTAssertNil(first.notice)
        // The battery level has arrived since; only the noise mode is still missing.
        second.update(info("two", noiseError: "no reply"))
        XCTAssertEqual(second.notice, "Noise: no reply")
        await second.setNoise(.on)
        XCTAssertEqual(second.notice, "no reply\nNoise: no reply")
        XCTAssertNil(second.pendingNoise)
    }
}
