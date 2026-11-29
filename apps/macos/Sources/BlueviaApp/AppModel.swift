import BlueviaFFI
import Foundation

/// Forwards state changes from bluevia's runtime thread to the model on the main actor.
final class StateRelay: StateListener, @unchecked Sendable {
    private weak var model: AppModel?

    init(model: AppModel) {
        self.model = model
    }

    func onState(state: State) {
        Task { @MainActor [weak model] in
            model?.state = state
        }
    }
}

/// The app's state: the device list, the open device and its live state.
@MainActor
final class AppModel: ObservableObject {
    @Published var devices: [DeviceEntry] = []
    @Published var scanning = false
    @Published var selected: DeviceEntry?
    @Published var state: State?
    /// A noise change is running; the control waits for the device's confirmation.
    @Published var settingNoise = false
    @Published var message: String?

    let isMock: Bool
    private let bluevia: Bluevia?
    private var device: Device?

    init() {
        let arguments = ProcessInfo.processInfo.arguments
        isMock = arguments.contains("--mock")
            || ProcessInfo.processInfo.environment["BLUEVIA_MOCK"] == "1"
        do {
            bluevia = isMock ? try Bluevia.mock() : try Bluevia.native()
        } catch {
            bluevia = nil
            message = Self.describe(error)
        }
    }

    /// The menu-bar title: the lowest battery level of the open device, if known.
    var batteryTitle: String? {
        // Only levels the device reports as known (an empty-looking case is not).
        guard let parts = state?.battery?.value.parts.filter(\.known), !parts.isEmpty else { return nil }
        let lowest = parts.map(\.percent).min() ?? 0
        return "\(lowest)%"
    }

    /// Lists devices for three seconds. Connects to nothing.
    func refresh() async {
        guard let bluevia, !scanning else { return }
        scanning = true
        defer { scanning = false }
        do {
            devices = try await bluevia.listDevices(windowMs: 3000)
                .sorted { ($0.connected ? 0 : 1, $0.name ?? $0.id) < ($1.connected ? 0 : 1, $1.name ?? $1.id) }
            message = devices.isEmpty ? "No devices found." : nil
        } catch {
            message = Self.describe(error)
        }
    }

    /// Opens `entry` and reads battery and noise mode once (read-only queries).
    func open(_ entry: DeviceEntry) async {
        guard let bluevia else { return }
        close()
        selected = entry
        message = nil
        do {
            let device = try await bluevia.open(id: entry.id, transport: entry.transport)
            self.device = device
            device.subscribe(listener: StateRelay(model: self))
            await read(device)
        } catch {
            message = Self.describe(error)
        }
    }

    private func read(_ device: Device) async {
        var notes: [String] = []
        do { _ = try await device.battery() } catch { notes.append("Battery: \(Self.describe(error))") }
        do { _ = try await device.noise(set: nil) } catch { notes.append("Noise: \(Self.describe(error))") }
        if !notes.isEmpty { message = notes.joined(separator: "\n") }
    }

    /// Sets the noise mode. Succeeds only when the device reports the new mode.
    func setNoise(_ mode: NoiseMode) async {
        guard let device, !settingNoise else { return }
        settingNoise = true
        defer { settingNoise = false }
        do {
            _ = try await device.noise(set: mode)
            message = nil
        } catch {
            message = Self.describe(error)
        }
    }

    func close() {
        device?.close()
        device = nil
        state = nil
        selected = nil
        message = nil
    }

    var offersNoise: Bool {
        state?.features.contains(.noise) ?? false
    }

    static func describe(_ error: Error) -> String {
        if case let BlueviaError.Failed(_, message) = error {
            return message
        }
        return String(describing: error)
    }
}
