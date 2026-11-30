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
            model?.update(state)
        }
    }
}

/// One device as the list shows it. A device can appear under several identities (OnePlus
/// earbuds: the BLE identity macOS holds, a second advertised one and a Classic one); named
/// identities are grouped into one row by name.
struct DeviceGroup: Identifiable, Equatable {
    /// The name, or the ID of an unnamed device. Also the key for remembering it.
    let id: String
    let name: String?
    let entries: [DeviceEntry]

    /// The identity to open: connected BLE (where the OPO driver works) before connected
    /// Classic, then any BLE, then Classic.
    var primary: DeviceEntry {
        entries.min { rank($0) < rank($1) }!
    }

    var connected: Bool { entries.contains(where: \.connected) }

    func contains(_ entry: DeviceEntry?) -> Bool {
        guard let entry else { return false }
        return entries.contains { $0.id == entry.id }
    }

    private func rank(_ entry: DeviceEntry) -> Int {
        switch (entry.connected, entry.transport) {
        case (true, .ble): return 0
        case (true, .classic): return 1
        case (false, .ble): return 2
        case (false, .classic): return 3
        }
    }
}

/// The app's state: the device list, the open device and its live state.
@MainActor
final class AppModel: ObservableObject {
    @Published private(set) var groups: [DeviceGroup] = []
    @Published var scanning = false
    @Published var selected: DeviceEntry?
    /// Whether the open device's details are shown; collapsing keeps it connected.
    @Published var expanded = true
    @Published var state: State?
    /// A noise change is running; the control waits for the device's confirmation.
    @Published var settingNoise = false
    /// The mode just chosen, shown until the device confirms it or the change fails.
    @Published var pendingNoise: NoiseMode?
    @Published var message: String?
    /// Devices (by group ID) opened automatically when macOS connects them.
    @Published private(set) var remembered: Set<String>

    let isMock: Bool
    private let bluevia: Bluevia?
    private var device: Device?
    /// The latest full scan and the latest look at what macOS holds.
    private var scanned: [DeviceEntry] = []
    private var held: [DeviceEntry] = []
    /// Groups opened automatically during their current connection; cleared when they
    /// disconnect, so a manual Disconnect is not undone right away.
    private var autoOpened: Set<String> = []
    /// Whether the open device's link was open at some point; a link that dropped after
    /// that is reopened, one that never opened is not retried.
    private var linkWasOpen = false
    private var poller: Task<Void, Never>?

    private static let rememberedKey = "rememberedDevices"
    /// How often to ask macOS which devices it holds. Only an OS query, no radio traffic.
    private static let pollInterval: UInt64 = 5_000_000_000

    init() {
        let arguments = ProcessInfo.processInfo.arguments
        isMock = arguments.contains("--mock")
            || ProcessInfo.processInfo.environment["BLUEVIA_MOCK"] == "1"
        var stored = UserDefaults.standard.stringArray(forKey: Self.rememberedKey) ?? []
        if stored.isEmpty,
           let earlier = UserDefaults(suiteName: "app.bluevia.menubar")?.stringArray(forKey: Self.rememberedKey)
        {
            // The app was called Bluevia (bundle app.bluevia.menubar) until 2026-11-30.
            stored = earlier
            UserDefaults.standard.set(earlier, forKey: Self.rememberedKey)
        }
        remembered = Set(stored)
        do {
            bluevia = isMock ? try Bluevia.mock() : try Bluevia.native()
        } catch {
            bluevia = nil
            message = Self.describe(error)
        }
        poller = Task { [weak self] in
            while !Task.isCancelled {
                await self?.pollHeld()
                try? await Task.sleep(nanoseconds: Self.pollInterval)
            }
        }
    }

    deinit {
        poller?.cancel()
    }

    /// The menu-bar title: the lowest battery level of the open device, if known.
    var batteryTitle: String? {
        // Only levels the device reports as known (an empty-looking case is not).
        guard let parts = state?.battery?.value.parts.filter(\.known), !parts.isEmpty else { return nil }
        let lowest = parts.map(\.percent).min() ?? 0
        return "\(lowest)%"
    }

    var selectedGroup: DeviceGroup? {
        groups.first { $0.contains(selected) }
    }

    // MARK: Listing

    /// Scans for three seconds and asks macOS what it holds. Connects to nothing.
    func refresh() async {
        guard let bluevia, !scanning else { return }
        scanning = true
        defer { scanning = false }
        do {
            scanned = try await bluevia.listDevices(windowMs: 3000)
            message = nil
        } catch {
            message = Self.describe(error)
        }
        await pollHeld()
    }

    /// Asks macOS which devices it holds, updates the list and opens remembered devices
    /// that just connected.
    func pollHeld() async {
        guard let bluevia else { return }
        guard let now = try? await bluevia.listConnectedDevices() else { return }
        held = now
        regroup()
        // A device that is no longer connected may be opened automatically again later.
        autoOpened = autoOpened.filter { id in groups.first { $0.id == id }?.connected ?? false }
        if state?.link == .closed {
            // The link dropped (such as the buds going into their case): forget its last
            // values, and reopen it if macOS has it again and it is remembered.
            let group = selectedGroup
            let reopen = linkWasOpen
            close()
            if reopen, let group, group.connected, remembered.contains(group.id) {
                autoOpened.insert(group.id)
                await open(group.primary, remember: false)
                return
            }
        }
        guard selected == nil, !scanning else { return }
        if let group = groups.first(where: {
            $0.connected && remembered.contains($0.id) && !autoOpened.contains($0.id)
        }) {
            autoOpened.insert(group.id)
            await open(group.primary, remember: false)
        }
    }

    private func regroup() {
        var entries = held
        for entry in scanned where !entries.contains(where: { $0.id == entry.id }) {
            // A scanned BLE device not held right now is not connected.
            entries.append(entry)
        }
        var named: [String: [DeviceEntry]] = [:]
        var unnamed: [DeviceGroup] = []
        // Classic devices no bluevia driver serves (AirPods, a watch, a phone) are left out;
        // BLE devices stay, since their protocol is only known once connected.
        for entry in entries where entry.supported {
            if let name = entry.name {
                named[name, default: []].append(entry)
            } else {
                unnamed.append(DeviceGroup(id: entry.id, name: nil, entries: [entry]))
            }
        }
        let grouped = named.map { DeviceGroup(id: $0.key, name: $0.key, entries: $0.value) }
        let sorted = (grouped + unnamed).sorted {
            ($0.connected ? 0 : 1, $0.name ?? "~", $0.id) < ($1.connected ? 0 : 1, $1.name ?? "~", $1.id)
        }
        if sorted != groups { groups = sorted }
    }

    // MARK: The open device

    /// Opens `entry` and reads battery and noise mode once (read-only queries). Opening by
    /// hand remembers the device for automatic opening.
    func open(_ entry: DeviceEntry, remember: Bool = true) async {
        guard let bluevia else { return }
        close()
        selected = entry
        expanded = true
        message = nil
        linkWasOpen = false
        if remember, let group = selectedGroup {
            setRemembered(group.id, true)
            autoOpened.insert(group.id)
        }
        do {
            let device = try await bluevia.open(id: entry.id, transport: entry.transport)
            self.device = device
            device.subscribe(listener: StateRelay(model: self))
            let answered = await read(device)
            if !answered, entry.transport == .ble,
               let classic = selectedGroup?.entries.first(where: {
                   $0.transport == .classic && $0.connected && $0.supported
               })
            {
                await open(classic, remember: false)
            }
        } catch {
            message = Self.describe(error)
        }
    }

    fileprivate func update(_ state: State) {
        if state.link == .open { linkWasOpen = true }
        if state.link == .closed {
            // Values from a closed link are no longer current; the next check reopens or
            // closes it.
            self.state = State(
                link: .closed, closedReason: state.closedReason, driver: state.driver,
                features: state.features, model: state.model, firmware: state.firmware,
                battery: nil, noise: nil)
            return
        }
        self.state = state
    }

    private func read(_ device: Device) async -> Bool {
        var notes: [String] = []
        var answered = false
        for (feature, read) in [
            ("Battery", { _ = try await device.battery() }),
            ("Noise", { _ = try await device.noise(set: nil) }),
        ] as [(String, () async throws -> Void)] {
            do {
                try await read()
                answered = true
            } catch BlueviaError.Failed(.unsupported, _) {
                // The device does not offer it; its section is simply not shown.
            } catch {
                notes.append("\(feature): \(Self.describe(error))")
            }
        }
        if !notes.isEmpty { message = notes.joined(separator: "\n") }
        return answered
    }

    /// Sets the noise mode. Succeeds only when the device reports the new mode.
    func setNoise(_ mode: NoiseMode) async {
        guard let device, !settingNoise else { return }
        settingNoise = true
        pendingNoise = mode
        defer {
            settingNoise = false
            pendingNoise = nil
        }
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

    // MARK: Remembering

    func isRemembered(_ group: DeviceGroup) -> Bool {
        remembered.contains(group.id)
    }

    func setRemembered(_ id: String, _ on: Bool) {
        if on { remembered.insert(id) } else { remembered.remove(id) }
        UserDefaults.standard.set(Array(remembered).sorted(), forKey: Self.rememberedKey)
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
