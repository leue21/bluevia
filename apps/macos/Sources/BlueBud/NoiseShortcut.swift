import AppKit
import Carbon.HIToolbox
import SwiftUI

/// A key with modifiers, as Carbon registers it, and the key's name for display.
struct KeyShortcut: Codable, Equatable {
    let keyCode: UInt32
    let modifiers: UInt32
    let key: String

    init(keyCode: UInt32, modifiers: UInt32, key: String) {
        self.keyCode = keyCode
        self.modifiers = modifiers
        self.key = key
    }

    /// Nil for keys that would take over normal typing: anything but a function key needs
    /// Control, Option or Command.
    init?(_ event: NSEvent) {
        let flags = event.modifierFlags
        var modifiers = 0
        if flags.contains(.control) { modifiers |= controlKey }
        if flags.contains(.option) { modifiers |= optionKey }
        if flags.contains(.shift) { modifiers |= shiftKey }
        if flags.contains(.command) { modifiers |= cmdKey }
        let code = Int(event.keyCode)
        let named = Self.functionKeys[code] ?? Self.namedKeys[code]
        guard let key = named ?? event.characters(byApplyingModifiers: [])?.uppercased(), !key.isEmpty,
              Self.functionKeys[code] != nil || modifiers & ~shiftKey != 0 else { return nil }
        self.init(keyCode: UInt32(code), modifiers: UInt32(modifiers), key: key)
    }

    var description: String {
        let symbols = [(controlKey, "⌃"), (optionKey, "⌥"), (shiftKey, "⇧"), (cmdKey, "⌘")]
        return symbols.filter { Int(modifiers) & $0.0 != 0 }.map(\.1).joined() + key
    }

    private static let functionKeys = [
        kVK_F1: "F1", kVK_F2: "F2", kVK_F3: "F3", kVK_F4: "F4", kVK_F5: "F5", kVK_F6: "F6",
        kVK_F7: "F7", kVK_F8: "F8", kVK_F9: "F9", kVK_F10: "F10", kVK_F11: "F11", kVK_F12: "F12",
        kVK_F13: "F13", kVK_F14: "F14", kVK_F15: "F15", kVK_F16: "F16", kVK_F17: "F17",
        kVK_F18: "F18", kVK_F19: "F19", kVK_F20: "F20",
    ]
    private static let namedKeys = [
        kVK_Space: "Space", kVK_Return: "↩", kVK_Tab: "⇥", kVK_Delete: "⌫", kVK_ForwardDelete: "⌦",
        kVK_LeftArrow: "←", kVK_RightArrow: "→", kVK_UpArrow: "↑", kVK_DownArrow: "↓",
        kVK_Home: "↖", kVK_End: "↘", kVK_PageUp: "⇞", kVK_PageDown: "⇟",
    ]
}

/// A system-wide hot key, registered until it is released. Needs no Accessibility permission.
@MainActor
final class HotKey {
    private static var actions: [UInt32: () -> Void] = [:]
    private static var lastID: UInt32 = 0
    private static var handler: EventHandlerRef?

    private let id: UInt32
    private let reference: EventHotKeyRef

    /// Nil when macOS refuses the combination.
    init?(_ shortcut: KeyShortcut, action: @escaping () -> Void) {
        guard Self.installHandler() else { return nil }
        Self.lastID += 1
        id = Self.lastID
        var reference: EventHotKeyRef?
        let status = RegisterEventHotKey(
            shortcut.keyCode, shortcut.modifiers, EventHotKeyID(signature: 0x424C_4255, id: id), // "BLBU"
            GetApplicationEventTarget(), 0, &reference)
        guard status == noErr, let reference else { return nil }
        self.reference = reference
        Self.actions[id] = action
    }

    func unregister() {
        UnregisterEventHotKey(reference)
        Self.actions[id] = nil
    }

    private static func installHandler() -> Bool {
        guard handler == nil else { return true }
        var pressed = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        return InstallEventHandler(GetApplicationEventTarget(), { _, event, _ in
            var key = EventHotKeyID()
            guard GetEventParameter(event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID),
                                    nil, MemoryLayout<EventHotKeyID>.size, nil, &key) == noErr
            else { return OSStatus(eventNotHandledErr) }
            // Carbon delivers application events on the main thread.
            MainActor.assumeIsolated { HotKey.actions[key.id]?() }
            return noErr
        }, 1, &pressed, nil, &handler) == noErr
    }
}

/// The stored shortcut for switching noise modes, and recording a new one.
@MainActor
final class NoiseShortcut: ObservableObject {
    static let key = "noiseShortcut.v1"

    @Published private(set) var shortcut: KeyShortcut?
    @Published private(set) var recording = false
    @Published private(set) var message: String?
    var action: () -> Void = {}

    private let defaults: UserDefaults
    private var hotKey: HotKey?
    private var monitor: Any?

    init(defaults: UserDefaults) {
        self.defaults = defaults
        shortcut = defaults.data(forKey: Self.key).flatMap { try? JSONDecoder().decode(KeyShortcut.self, from: $0) }
    }

    /// Registers the stored shortcut.
    func activate() {
        guard hotKey == nil, let shortcut else { return }
        hotKey = HotKey(shortcut) { [weak self] in self?.action() }
        message = hotKey == nil ? "macOS refused the shortcut \(shortcut.description)." : nil
    }

    private func deactivate() {
        hotKey?.unregister()
        hotKey = nil
    }

    /// Takes the next key press in BlueBud's window. The current shortcut pauses meanwhile,
    /// so that it can be pressed again.
    func record() {
        guard !recording else { return }
        deactivate()
        message = nil
        recording = true
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            MainActor.assumeIsolated { self?.pressed(event) }
            return nil
        }
    }

    func pressed(_ event: NSEvent) {
        if Int(event.keyCode) == kVK_Escape { return cancel() }
        guard let new = KeyShortcut(event) else {
            message = "Use Control, Option or Command with a key."
            return
        }
        set(new)
    }

    func cancel() {
        guard recording else { return }
        stopRecording()
        message = nil
        activate()
    }

    /// Keeps the previous shortcut when macOS refuses `new`.
    func set(_ new: KeyShortcut?) {
        stopRecording()
        deactivate()
        let previous = shortcut
        shortcut = new
        activate()
        if new != nil, hotKey == nil {
            let refusal = message
            shortcut = previous
            activate()
            message = refusal
            return
        }
        message = nil
        defaults.set(new.flatMap { try? JSONEncoder().encode($0) }, forKey: Self.key)
    }

    private func stopRecording() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        recording = false
    }
}

/// The entries in BlueBud's options menu.
struct NoiseShortcutItems: View {
    @ObservedObject var model: NoiseShortcut

    var body: some View {
        Button(model.shortcut.map { "Noise Mode Shortcut: \($0.description)…" } ?? "Set Noise Mode Shortcut…") {
            model.record()
        }
        if model.shortcut != nil {
            Button("Remove Noise Mode Shortcut") { model.set(nil) }
        }
    }
}

/// Shown in the menu while a shortcut is recorded or was refused.
struct NoiseShortcutRow: View {
    @ObservedObject var model: NoiseShortcut

    var body: some View {
        if model.recording || model.message != nil {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    if model.recording { Text("Press a shortcut to switch noise modes") }
                    if let message = model.message {
                        Text(message).foregroundStyle(.secondary)
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                Spacer()
                if model.recording {
                    Button("Cancel") { model.cancel() }.controlSize(.small)
                }
            }
            .font(.caption)
            .padding(.horizontal, 14)
            .padding(.vertical, 6)
            .onDisappear { model.cancel() }
        }
    }
}
