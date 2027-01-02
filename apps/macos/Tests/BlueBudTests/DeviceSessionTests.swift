import BlueviaFFI
import class SwiftUI.NSHostingView
import struct SwiftUI.Color
import struct SwiftUI.VStack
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
    /// Set for headphones that take their own curve.
    var curve: [Int16]?
    private(set) var changes: [EqualizerChange] = []
    private var preset: UInt8?
    func equalizer(set: EqualizerChange?) async throws -> Equalizer {
        if let set { changes.append(set) }
        switch set {
        case .preset(let index):
            preset = index
            if curve != nil { curve = Array(repeating: 10 * Int16(index), count: 8) }
        case .curve(let gains):
            try await Task.sleep(nanoseconds: 50_000_000)
            (preset, curve) = (nil, gains)
        case nil: break
        }
        return Equalizer(current: curve == nil ? preset ?? 0 : preset, presets: ["A", "B"],
                         curve: curve.map { EqualizerCurve(frequencies: [100, 200, 400, 800, 1600, 3200, 6400, 12800],
                                                           gains: $0, limit: 60) })
    }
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

    func testAPresetKeepsTheUsersOwnCurveOnTheMac() async throws {
        let suite = "BlueBudTests-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let own: [Int16] = [-60, 60, 23, 40, 22, 60, -4, 16]
        let device = FakeDevice()
        device.curve = own
        let session = session()
        session.savedCurves = SavedCurves(defaults: defaults)
        session.attach(device)
        session.update(openState(80))
        await session.loadSetting(.equalizer(nil))
        await session.loadSetting(.equalizer(.preset(index: 1)))
        XCTAssertEqual(session.equalizer?.current, 1)
        let curve = try XCTUnwrap(session.equalizer?.curve)
        XCTAssertNotEqual(curve.gains, own)
        let saved = SavedCurves(defaults: defaults)
        XCTAssertEqual(saved.curve(for: session.entry, like: curve), own)
        // One for other bands, or out of range, is not used.
        saved.save([0], for: session.entry)
        XCTAssertNil(saved.curve(for: session.entry, like: curve))
        saved.save([61, 0, 0, 0, 0, 0, 0, 0], for: session.entry)
        XCTAssertNil(saved.curve(for: session.entry, like: curve))
    }

    func testOnlyTheLastOfSeveralQuickCurvesFollows() async throws {
        let device = FakeDevice()
        device.curve = Array(repeating: 0, count: 8)
        let session = session()
        session.attach(device)
        session.update(openState(80))
        func flat(_ gain: Int16) -> [Int16] { Array(repeating: gain, count: 8) }
        let first = Task { await session.setCurve(flat(10)) }
        while session.pendingCurve == nil { await Task.yield() }
        await session.setCurve(flat(20))
        await session.setCurve(flat(30))
        XCTAssertEqual(session.pendingCurve, flat(30), "shown at once")
        await first.value
        XCTAssertEqual(device.changes, [.curve(gains: flat(10)), .curve(gains: flat(30))])
        XCTAssertEqual(session.equalizer?.curve?.gains, flat(30))
        XCTAssertNil(session.pendingCurve)
    }

    func testBandSlidersMoveInHalfDecibels() {
        XCTAssertEqual(BandSlider.gain(at: 42, limit: 60), 0)
        XCTAssertEqual(BandSlider.gain(at: -50, limit: 60), 60)
        XCTAssertEqual(BandSlider.gain(at: 500, limit: 60), -60)
        XCTAssertEqual(BandSlider.gain(at: 30, limit: 60) % BandSlider.step, 0)
        XCTAssertEqual([100, 1600, 12800].map(BandSlider.label(hertz:)).count, 3)
        XCTAssertEqual(BandSlider.label(hertz: 800), "800")
    }

    /// Set BLUEBUD_SNAPSHOT to a file path to look at the equalizer.
    func testTheEqualizerRenders() async throws {
        let device = FakeDevice()
        device.curve = [40, 30, 10, 0, -15, 20, 35, -60]
        let session = session()
        session.attach(device)
        session.update(openState(80))
        await session.loadSetting(.equalizer(nil))
        let equalizer = try XCTUnwrap(session.equalizer), curve = try XCTUnwrap(equalizer.curve)
        let view = VStack(alignment: .leading, spacing: 6) {
            CurveEqualizer(session: session, equalizer: equalizer, curve: curve, adjusting: true)
        }
        let host = NSHostingView(rootView: view.font(.caption).padding(12).frame(width: 324)
            .background(Color(nsColor: .windowBackgroundColor)))
        host.appearance = NSAppearance(named: .darkAqua)
        host.frame = NSRect(origin: .zero, size: host.fittingSize)
        XCTAssertGreaterThan(host.frame.height, 100, "the bands are shown")
        guard let path = ProcessInfo.processInfo.environment["BLUEBUD_SNAPSHOT"] else { return }
        host.layoutSubtreeIfNeeded()
        let image = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: image)
        try image.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: path))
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
        await first.loadSetting(.equalizer(.preset(index: 1)))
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
