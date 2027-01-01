import Foundation

/// Output routing and volume. Separate from the device list, so that moving a volume slider
/// does not redraw device state.
@MainActor
final class AudioModel: ObservableObject {
    @Published private(set) var shared: SharedAudio
    @Published private(set) var message: String?
    /// Whether `message` is from a refresh, whose next success settles it.
    private var messageFromRefresh = false
    /// Called after outputs, routing or volumes changed.
    var onChange: (() -> Void)?

    private static let preferredOutputKey = "preferredOutputAddress"
    private let defaults: UserDefaults

    init(shared: SharedAudio = SharedAudio(), defaults: UserDefaults = .standard) {
        self.shared = shared
        self.defaults = defaults
    }

    func output(for group: DeviceGroup) -> AudioOutput? {
        guard let address = group.connectedAddress else { return nil }
        return shared.outputs.first { $0.address == address }
    }

    /// `requested` by the user, a successful refresh also settles the error of an action.
    func refresh(requested: Bool = false) {
        if attempt({ try $0.refresh() }) {
            if requested || messageFromRefresh { clearMessage() }
        } else {
            messageFromRefresh = true
        }
    }

    func select(_ output: AudioOutput) {
        if attempt({ try $0.select(output) }) {
            defaults.set(output.address, forKey: Self.preferredOutputKey)
            clearMessage()
        }
    }

    func setVolume(_ level: Float, on output: AudioOutput) {
        if attempt({ try $0.setVolume(level, on: output) }) { clearMessage() }
    }

    /// `selectedAddress` is the headset to prefer when sharing ends.
    func toggleSharing(selectedAddress: String?) {
        let preferred = defaults.string(forKey: Self.preferredOutputKey)
        let succeeded = attempt {
            if $0.sharing {
                try $0.stop(selectedAddress: selectedAddress, preferredAddress: preferred)
            } else {
                try $0.start()
            }
        }
        if succeeded { clearMessage() }
    }

    func endSession() {
        guard shared.active else { return }
        attempt { try $0.endSession() }
    }

    /// Applies `change` and publishes only an actual difference, also after an error: a
    /// failed change may have ended the shared session.
    @discardableResult
    private func attempt(_ change: (inout SharedAudio) throws -> Void) -> Bool {
        var next = shared
        var failure: Error?
        do { try change(&next) } catch { failure = error }
        if !next.hasSameContent(as: shared) {
            shared = next
            onChange?()
        }
        if let failure {
            messageFromRefresh = false
            if message != failure.localizedDescription { message = failure.localizedDescription }
        }
        return failure == nil
    }

    private func clearMessage() {
        messageFromRefresh = false
        if message != nil { message = nil }
    }
}
