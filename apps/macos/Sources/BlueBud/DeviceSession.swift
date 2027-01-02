import BlueviaFFI
import Foundation

/// Forwards state changes from bluevia's runtime thread to the session on the main actor.
private final class StateRelay: StateListener, @unchecked Sendable {
    private weak var session: DeviceSession?

    init(session: DeviceSession) {
        self.session = session
    }

    func onState(state: State) {
        Task { @MainActor [weak session] in
            session?.update(state)
        }
    }
}

/// One open device as the interface sees it: the manager's view of its connection, its live
/// state and the requests made here. Sessions are independent of each other; reopening a
/// device makes a new one.
@MainActor
final class DeviceSession: ObservableObject {
    enum Setting: Equatable {
        case equalizer(EqualizerChange?)
        case gestures
    }

    /// The connection as the manager sees it, including why it or a first reading failed.
    @Published private(set) var info: SessionInfo
    /// Whether the details are shown; collapsing keeps the device connected.
    @Published var expanded: Bool
    @Published private(set) var state: State?
    /// A noise change is running; the control waits for the device's confirmation.
    @Published private(set) var settingNoise = false
    /// The mode just chosen, shown until the device confirms it or the change fails.
    @Published private(set) var pendingNoise: NoiseMode?
    @Published private(set) var equalizer: Equalizer?
    /// The curve last chosen, until the device confirms it or the change fails.
    @Published private(set) var pendingCurve: [Int16]?
    @Published private(set) var gestures: [Gesture]?
    @Published private(set) var loadingSetting: Setting?
    @Published private(set) var equalizerError: String?
    @Published private(set) var gestureError: String?
    @Published private var message: String?
    /// Called after every change of `state`.
    var onChange: ((DeviceSession) -> Void)?
    var savedCurves: SavedCurves?

    private var device: DeviceProtocol?
    private var closed = false

    init(info: SessionInfo, expanded: Bool = true) {
        self.info = info
        self.expanded = expanded
    }

    var id: UInt64 { info.id }
    var entry: DeviceEntry { info.entry }
    /// The connection could not be established; a later attempt needs a new session.
    var failed: Bool { info.phase == .failed }
    /// Whether the session has its device, which takes until the connection is made.
    var attached: Bool { device != nil }

    /// What went wrong last, for the device's details.
    var notice: String? {
        if failed, let reason = info.reason { return reason }
        // A value that arrived later settles its failed first reading.
        let notes = [
            message,
            state?.battery == nil ? info.batteryError.map { "Battery: \($0)" } : nil,
            state?.noise == nil ? info.noiseError.map { "Noise: \($0)" } : nil,
        ].compactMap { $0 }
        return notes.isEmpty ? nil : notes.joined(separator: "\n")
    }

    var batteryParts: [BatteryPart] { state?.battery?.value.parts ?? [] }

    var pendingPreset: UInt8? {
        if case .equalizer(.preset(let index)) = loadingSetting { return index }
        return nil
    }

    var offersNoise: Bool { offers(.noise) }
    var offersNoiseStatus: Bool { offers(.noiseStatus) }
    var offersEqualizer: Bool { state?.link == .open && offers(.equalizer) }
    var offersGestures: Bool { state?.link == .open && offers(.gestures) }

    private func offers(_ feature: FeatureKind) -> Bool {
        state?.features.contains(feature) == true
    }

    // MARK: Connection

    func update(_ new: SessionInfo) {
        if new != info { info = new }
    }

    func attach(_ device: DeviceProtocol) {
        self.device = device
        device.subscribe(listener: StateRelay(session: self))
    }

    /// The manager ended the connection; later replies and reports are ignored.
    func close() {
        closed = true
        onChange = nil
        device = nil
    }

    func update(_ new: State) {
        guard !closed else { return }
        var new = new
        if new.link == .closed {
            resetSettings()
            // Values from a closed link are no longer current.
            new.battery = nil
            new.noise = nil
        }
        // Periodic replies mostly repeat the last values; those need no redraw.
        if let state, state.hasSameContent(as: new) { return }
        state = new
        onChange?(self)
    }

    private func resetSettings() {
        equalizer = nil
        gestures = nil
        equalizerError = nil
        gestureError = nil
        loadingSetting = nil
    }

    // MARK: Requests

    /// Sets the noise mode; a failure shows in `notice`.
    func setNoise(_ mode: NoiseMode) async {
        try? await changeNoise(mode)
    }

    /// Sets the noise mode. Succeeds only when the device reports the new mode.
    func changeNoise(_ mode: NoiseMode) async throws {
        guard let device, !settingNoise else { throw DeviceActionError.busy }
        settingNoise = true
        pendingNoise = mode
        defer {
            settingNoise = false
            pendingNoise = nil
        }
        do {
            _ = try await device.noise(set: mode)
            message = nil
            // The listener reports it a moment later; the next change builds on it now.
            update(device.state())
        } catch {
            let reason = Self.describe(error)
            message = reason
            throw DeviceActionError.failed(reason)
        }
    }

    func loadSetting(_ setting: Setting) async {
        guard let device, loadingSetting == nil else { return }
        loadingSetting = setting
        defer { loadingSetting = nil }
        do {
            switch setting {
            case .equalizer(let target):
                guard offersEqualizer else { return }
                equalizerError = nil
                let result = try await device.equalizer(set: target)
                guard !closed, offersEqualizer else { return }
                equalizer = result
                if result.current == nil, let curve = result.curve {
                    savedCurves?.save(curve.gains, for: entry)
                }
            case .gestures:
                guard offersGestures else { return }
                gestureError = nil
                let result = try await device.gestures()
                guard !closed, offersGestures else { return }
                gestures = result
            }
        } catch {
            guard !closed, state?.link == .open else { return }
            switch setting {
            case .equalizer:
                equalizer = nil
                equalizerError = "Couldn’t confirm the equalizer. " + Self.describe(error)
            case .gestures:
                gestures = nil
                gestureError = "Couldn’t read touch controls. " + Self.describe(error)
            }
        }
    }

    /// Sets the user's own equalizer curve. Curves chosen while one is being set replace each
    /// other; only the last one follows.
    func setCurve(_ gains: [Int16]) async {
        let running = pendingCurve != nil
        pendingCurve = gains
        guard !running else { return }
        defer { pendingCurve = nil }
        while let next = pendingCurve, offersEqualizer {
            guard loadingSetting == nil else {
                try? await Task.sleep(nanoseconds: 50_000_000)
                continue
            }
            await loadSetting(.equalizer(.curve(gains: next)))
            if equalizerError != nil || pendingCurve == next { return }
        }
    }

    static func describe(_ error: Error) -> String {
        if case let BlueviaError.Failed(_, message) = error {
            return message
        }
        if let error = error as? DeviceActionError { return error.localizedDescription }
        return String(describing: error)
    }
}

extension State {
    /// Equal apart from when and how the values arrived.
    func hasSameContent(as other: State) -> Bool {
        func content(_ state: State) -> State {
            var state = state
            state.battery?.atMs = 0
            state.battery?.origin = .reply
            state.noise?.atMs = 0
            state.noise?.origin = .reply
            return state
        }
        return content(self) == content(other)
    }
}
