import XCTest
@testable import BlueBud

final class SharedAudioTests: XCTestCase {
    private final class Router: AudioRouting {
        var outputs = [
            AudioOutput(id: 1, uid: "a", name: "A"),
            AudioOutput(id: 2, uid: "b", name: "B"),
        ]
        var levels: [UInt32: Float] = [1: 0.5, 2: 0.4]
        func volume(_ id: UInt32) -> Float? { levels[id] }
        func setVolume(_ level: Float, on id: UInt32) { levels[id] = level }
        var selected: UInt32 = 1
        var destroyed: [UInt32] = []
        var failSelection = false
        var failListing = false
        var members: [UInt32: Set<UInt32>] = [3: [1, 2]]
        func activeMembers(of id: UInt32) -> Set<UInt32> { members[id] ?? [] }

        func bluetoothOutputs() throws -> [AudioOutput] {
            if failListing { throw NSError(domain: "Test", code: 2) }
            return outputs
        }
        func current() -> UInt32 { selected }
        func select(_ id: UInt32) throws {
            if failSelection { throw NSError(domain: "Test", code: 1) }
            selected = id
        }
        func create(_ first: AudioOutput, _ second: AudioOutput) -> UInt32 {
            XCTAssertEqual([first, second], outputs)
            return 3
        }
        func destroy(_ id: UInt32) { destroyed.append(id) }
    }

    @MainActor
    func testARecoveredRefreshClearsOnlyItsOwnError() {
        let router = Router()
        let audio = AudioModel(shared: SharedAudio(audio: router))
        router.failListing = true
        audio.refresh()
        XCTAssertNotNil(audio.message)
        router.failListing = false
        audio.refresh()
        XCTAssertNil(audio.message)
        // A failed action stays visible across later refreshes.
        audio.setVolume(2, on: router.outputs[0])
        XCTAssertNotNil(audio.message)
        audio.refresh()
        XCTAssertNotNil(audio.message)
        // Asking for a refresh, or an action that works, settles it.
        audio.refresh(requested: true)
        XCTAssertNil(audio.message)
        audio.setVolume(2, on: router.outputs[0])
        XCTAssertNotNil(audio.message)
        audio.setVolume(0.3, on: router.outputs[0])
        XCTAssertNil(audio.message)
        // A refresh error that replaced an action's error goes with the next success.
        audio.setVolume(2, on: router.outputs[0])
        router.failListing = true
        audio.refresh()
        router.failListing = false
        audio.refresh()
        XCTAssertNil(audio.message)
    }

    func testOnlyBluetoothAddressesAreEligibleForCachedBatteryLookups() {
        for uid in ["AA-BB-CC-00-01-02:output", "AA:BB:CC:00:01:02"] {
            XCTAssertEqual(AudioOutput(id: 1, uid: uid, name: "Pair").bluetoothAddress, "aa-bb-cc-00-01-02")
        }
        for uid in ["opaque:output", "AA-BB-CC-DD-EE-GG:output", "00-01-02-03-04-05:input"] {
            XCTAssertNil(AudioOutput(id: 1, uid: uid, name: "Pair").bluetoothAddress)
        }
    }

    func testRoutesFollowDefaultAndExistingMultiOutputByAddress() throws {
        let router = Router()
        router.outputs = [
            AudioOutput(id: 1, uid: "AA-BB:output", name: "Headset"),
            AudioOutput(id: 2, uid: "CC-DD:output", name: "Headset"),
        ]
        var sharing = SharedAudio(audio: router)
        try sharing.refresh()
        XCTAssertEqual(sharing.routedAddresses, ["aa-bb"])
        router.selected = 4
        router.members[4] = [1, 2]
        try sharing.refresh()
        XCTAssertEqual(sharing.routedAddresses, ["aa-bb", "cc-dd"])
        XCTAssertFalse(sharing.active)
        router.selected = 5
        try sharing.refresh()
        XCTAssertTrue(sharing.routedAddresses.isEmpty)
    }

    func testStopChoosesOneHeadsetAndUpdatesSpeakerIndicators() throws {
        for (previous, selected, expected): (UInt32, String?, UInt32) in [
            (1, "b", 1), (2, "a", 2), (4, "B", 2), (4, nil, 1), (4, "missing", 1),
        ] {
            let router = Router()
            router.selected = previous
            router.members[4] = [1, 2]
            var sharing = SharedAudio(audio: router)
            try sharing.refresh()
            if previous != 4 { try sharing.start() }
            try sharing.stop(selectedAddress: selected)
            XCTAssertEqual(router.selected, expected)
            XCTAssertEqual(sharing.routedAddresses, [expected == 1 ? "a" : "b"])
            XCTAssertEqual(router.destroyed, previous == 4 ? [] : [3])
            XCTAssertFalse(sharing.active)
        }
    }

    func testStopSkipsDisconnectedPreviousHeadset() throws {
        let router = Router()
        var sharing = SharedAudio(audio: router)
        try sharing.refresh()
        try sharing.start()
        router.outputs.removeFirst()
        try sharing.stop(selectedAddress: "a")
        XCTAssertEqual(router.selected, 2)
        XCTAssertEqual(sharing.routedAddresses, ["b"])
    }

    func testDisconnectRestoresPreviousOutput() throws {
        let router = Router()
        var sharing = SharedAudio(audio: router)
        try sharing.refresh()
        try sharing.start()
        XCTAssertEqual(router.selected, 3)
        XCTAssertEqual(sharing.routedAddresses, ["a", "b"])
        router.outputs.removeLast()
        try sharing.refresh()
        XCTAssertFalse(sharing.active)
        XCTAssertEqual(router.selected, 1)
        XCTAssertEqual(router.destroyed, [3])
    }

    func testManualSwitchSurvivesStop() throws {
        let router = Router()
        var sharing = SharedAudio(audio: router)
        try sharing.refresh()
        try sharing.start()
        router.selected = 2
        try sharing.stop()
        XCTAssertEqual(router.selected, 2)
        XCTAssertEqual(sharing.routedAddresses, ["b"])
        XCTAssertEqual(router.destroyed, [3])
    }

    func testFailedSelectionCleansUp() throws {
        let router = Router()
        var sharing = SharedAudio(audio: router)
        try sharing.refresh()
        router.failSelection = true
        XCTAssertThrowsError(try sharing.start())
        XCTAssertFalse(sharing.active)
        XCTAssertEqual(router.destroyed, [3])
    }

    func testChangedPairCannotStart() throws {
        let router = Router()
        var sharing = SharedAudio(audio: router)
        try sharing.refresh()
        router.outputs.removeLast()
        XCTAssertThrowsError(try sharing.start())
        XCTAssertFalse(sharing.active)
        XCTAssertEqual(router.selected, 1)
    }

    func testSelectingOneOutputEndsOnlyOurSession() throws {
        let router = Router()
        var sharing = SharedAudio(audio: router)
        try sharing.refresh()
        try sharing.start()
        try sharing.select(router.outputs[1])
        XCTAssertEqual(router.selected, 2)
        XCTAssertFalse(sharing.sharing)
        XCTAssertEqual(router.destroyed, [3])
        XCTAssertEqual(sharing.routedAddresses, ["b"])
        router.selected = 4
        router.members[4] = [1, 2]
        try sharing.refresh()
        XCTAssertTrue(sharing.sharing)
        XCTAssertThrowsError(try sharing.start())
        try sharing.stop(preferredAddress: "b")
        XCTAssertEqual(router.selected, 2)
        XCTAssertEqual(router.destroyed, [3])
    }

    func testVolumeIsIndependentAndUnsupportedControlsAreUnavailable() throws {
        let router = Router()
        var sharing = SharedAudio(audio: router)
        try sharing.refresh()
        try sharing.setVolume(0.25, on: router.outputs[1])
        XCTAssertEqual(router.levels, [1: 0.5, 2: 0.25])
        XCTAssertEqual(sharing.volumes["b"], 0.25)
        XCTAssertThrowsError(try sharing.setVolume(1.1, on: router.outputs[0]))
        router.levels[2] = nil
        try sharing.refresh()
        XCTAssertNil(sharing.volumes["b"])
        XCTAssertThrowsError(try sharing.setVolume(0.9, on: router.outputs[1]))
    }
}
