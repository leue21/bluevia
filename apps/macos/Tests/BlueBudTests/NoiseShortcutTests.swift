import AppKit
import Carbon.HIToolbox
import XCTest
@testable import BlueBud

@MainActor
final class NoiseShortcutTests: XCTestCase {
    private var suite = ""
    private var defaults: UserDefaults!

    override func setUp() async throws {
        suite = "BlueBudTests-\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suite)
    }

    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: suite)
    }

    private func press(_ key: Int, _ flags: NSEvent.ModifierFlags = []) throws -> NSEvent {
        try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: 0,
            context: nil, characters: "", charactersIgnoringModifiers: "", isARepeat: false,
            keyCode: UInt16(key)))
    }

    func testOnlyCombinationsThatLeaveTypingAloneAreAccepted() throws {
        XCTAssertNil(KeyShortcut(try press(kVK_Space)))
        XCTAssertNil(KeyShortcut(try press(kVK_Space, .shift)))
        XCTAssertEqual(KeyShortcut(try press(kVK_F5))?.description, "F5")
        XCTAssertEqual(KeyShortcut(try press(kVK_Space, [.command, .shift, .option, .control]))?.description,
                       "⌃⌥⇧⌘Space")
    }

    func testAShortcutIsStoredReplacedAndRemoved() throws {
        // An unlikely combination: it is registered with macOS while the test runs.
        let all: NSEvent.ModifierFlags = [.command, .shift, .option, .control]
        let model = NoiseShortcut(defaults: defaults)
        model.record()
        XCTAssertTrue(model.recording)
        model.pressed(try press(kVK_Space))
        XCTAssertTrue(model.recording, "waits for a usable one")
        XCTAssertNotNil(model.message)
        model.pressed(try press(kVK_F19, all))
        XCTAssertFalse(model.recording)
        XCTAssertNil(model.message)
        XCTAssertEqual(NoiseShortcut(defaults: defaults).shortcut?.description, "⌃⌥⇧⌘F19")

        model.record()
        model.pressed(try press(kVK_Escape))
        XCTAssertFalse(model.recording)
        XCTAssertEqual(model.shortcut?.description, "⌃⌥⇧⌘F19", "Escape keeps it")

        model.set(nil)
        XCTAssertNil(NoiseShortcut(defaults: defaults).shortcut)
    }
}
