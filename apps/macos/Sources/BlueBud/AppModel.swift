import BlueviaFFI
import AppKit

/// Forwards state changes from bluevia's runtime thread to the model on the main actor.
final class StateRelay: StateListener, @unchecked Sendable {
    private weak var model: AppModel?
    private let sessionID: UUID

    init(model: AppModel, sessionID: UUID) {
        self.model = model
        self.sessionID = sessionID
    }

    func onState(state: State) {
        let sessionID = sessionID
        Task { @MainActor [weak model] in
            model?.update(state, sessionID: sessionID)
        }
    }
}

/// Presentation of a logical device resolved by the shared Rust identity layer.
struct DeviceGroup: Identifiable, Equatable {
    let info: DeviceGroupInfo
    var id: String { info.id }
    var name: String? { info.name }
    var entries: [DeviceEntry] { info.entries }
    var connected: Bool { info.connected }
    var connectedAddress: String? {
        entries.first { $0.transport == .classic && $0.connected }?.id
            .lowercased().replacingOccurrences(of: ":", with: "-")
    }

    var primary: DeviceEntry {
        entries.first { deviceEndpointKey(transport: $0.transport, id: $0.id) == info.primaryKey }!
    }

    func contains(_ entry: DeviceEntry?) -> Bool {
        guard let entry else { return false }
        return entries.contains { $0.id == entry.id && $0.transport == entry.transport }
    }

    static func grouped(_ entries: [DeviceEntry], associations: [DeviceAssociation] = []) -> [DeviceGroup] {
        groupDevices(entries: entries, associations: associations).map { DeviceGroup(info: $0) }
    }
}

/// Opaque endpoint links are stored only in local preferences, never in repository data.
struct SavedDeviceAssociation: Codable, Equatable {
    let id: String
    let endpointKeys: [String]
    let preferredKey: String?

    var binding: DeviceAssociation {
        DeviceAssociation(id: id, endpointKeys: endpointKeys, preferredKey: preferredKey)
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

    @Published private(set) var headsetLevels: [String: UInt8] = [:]
    private var batteryPollID = UUID()

    @Published private(set) var sharedAudio = SharedAudio()

    func reportCompatibility(_ group: DeviceGroup) {
        var entry = group.primary
        if group.contains(selected), let selected,
           let current = group.entries.first(where: { $0.id == selected.id && $0.transport == selected.transport }) {
            entry = current
            if let driver = state?.driver { entry.driver = driver }
        }
        let volume = sharedAudio.outputs.first { $0.address == group.connectedAddress }
            .map { sharedAudio.volumes[$0.address] != nil }
        let snapshot = diagnosticReport(
            entry: entry, mock: isMock, batteryReading: reading(for: group) == nil ? nil : true,
            volumeControl: volume)
        Contribution.show(snapshot: snapshot, localName: group.name ?? "Unnamed device")
    }

    private static let preferredOutputKey = "preferredOutputAddress"
    private var lowBatteryAlerts = LowBatteryAlerts()

    func selectOutput(_ output: AudioOutput) {
        do {
            try sharedAudio.select(output)
            UserDefaults.standard.set(output.address, forKey: Self.preferredOutputKey)
            message = nil
        } catch {
            message = error.localizedDescription
        }
    }

    func setVolume(_ level: Float, on output: AudioOutput) {
        do {
            try sharedAudio.setVolume(level, on: output)
        } catch {
            message = error.localizedDescription
        }
    }

    func reading(for group: DeviceGroup) -> BatteryReading? {
        let parts = group.contains(selected) ? state?.battery?.value.parts ?? [] : []
        return BatteryReading(parts: parts, fallback: group.connectedAddress.flatMap { headsetLevels[$0] })
    }

    func toggleSharedAudio() {
        do {
            if sharedAudio.sharing {
                try sharedAudio.stop(selectedAddress: selectedGroup?.connectedAddress,
                                     preferredAddress: UserDefaults.standard.string(forKey: Self.preferredOutputKey))
            } else {
                try sharedAudio.start()
            }
            message = nil
        } catch {
            message = error.localizedDescription
        }
    }

    @objc private func stopSharingOnQuit(_ notification: Notification) {
        guard sharedAudio.active else { return }
        do { try sharedAudio.endSession() } catch { message = error.localizedDescription }
    }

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
    private var associations: [SavedDeviceAssociation]
    private var sessionID = UUID()
    private var notificationPolicy = DeviceNotificationPolicy()
    private let notifications = DeviceNotificationPresenter()

    private static let rememberedKey = "rememberedDeviceGroups.v1"
    private static let associationsKey = "deviceAssociations.v1"
    /// How often to ask macOS which devices it holds. Only an OS query, no radio traffic.
    private static let pollInterval: UInt64 = 5_000_000_000

    init() {
        let arguments = ProcessInfo.processInfo.arguments
        isMock = arguments.contains("--mock")
            || ProcessInfo.processInfo.environment["BLUEVIA_MOCK"] == "1"
        remembered = Set(UserDefaults.standard.stringArray(forKey: Self.rememberedKey) ?? [])
        associations = UserDefaults.standard.data(forKey: Self.associationsKey)
            .flatMap { try? JSONDecoder().decode([SavedDeviceAssociation].self, from: $0) } ?? []
        do {
            bluevia = isMock ? try Bluevia.mock() : try Bluevia.native()
        } catch {
            bluevia = nil
            message = Self.describe(error)
        }
        NotificationCenter.default.addObserver(self, selector: #selector(stopSharingOnQuit(_:)),
                                               name: NSApplication.willTerminateNotification, object: nil)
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
        guard let group = selectedGroup, let level = reading(for: group) else { return nil }
        return "\(level.percent)%"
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
        if !isMock {
            do {
                try sharedAudio.refresh()
            } catch {
                message = error.localizedDescription
            }
        }
        guard let bluevia else { return }
        guard let now = try? await bluevia.listConnectedDevices() else { return }
        held = now
        regroup()
        let pollID = UUID()
        batteryPollID = pollID
        var levels: [String: UInt8] = [:]
        let addresses = Set(groups.compactMap(\.connectedAddress))
            .union(sharedAudio.outputs.compactMap(\.bluetoothAddress))
        for address in addresses {
            // An unavailable cached reading must not interrupt discovery or control sessions.
            levels[address] = try? await bluevia.cachedHeadsetBattery(address: address)
            guard batteryPollID == pollID else { return }
        }
        if levels != headsetLevels { headsetLevels = levels }
        for notification in notificationPolicy.connections(groups) {
            notifications.show(notification)
        }
        if UserDefaults.standard.bool(forKey: LowBatteryAlerts.key) {
            let connected = groups.filter(\.connected)
            lowBatteryAlerts.retain(Set(connected.map(\.id)))
            for group in connected {
                guard let reading = reading(for: group),
                      lowBatteryAlerts.shouldNotify(group.id, reading) else { continue }
                notifications.show(DeviceNotification(
                    deviceID: group.id, name: group.name ?? "Headphones", subtitle: "Low Battery",
                    symbol: "battery.25", batteryPercent: Int(reading.percent), reason: .lowBattery))
            }
        }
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
        for entry in scanned where !entries.contains(where: { $0.id == entry.id && $0.transport == entry.transport }) {
            // A scanned BLE device not held right now is not connected.
            var nearby = entry
            nearby.connected = false
            entries.append(nearby)
        }
        let sorted = DeviceGroup.grouped(entries, associations: associations.map(\.binding))
        if sorted != groups { groups = sorted }
    }

    // MARK: The open device

    /// Opens `entry` and reads battery and noise mode once (read-only queries). Opening by
    /// hand remembers the device for automatic opening.
    func open(_ entry: DeviceEntry, remember: Bool = true) async {
        guard let bluevia else { return }
        close()
        let sessionID = self.sessionID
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
            guard self.sessionID == sessionID else {
                device.close()
                return
            }
            self.device = device
            device.subscribe(listener: StateRelay(model: self, sessionID: sessionID))
            let answered = await read(device, sessionID: sessionID)
            guard self.sessionID == sessionID else { return }
            if answered, let group = selectedGroup, remembered.contains(group.id) {
                saveAssociation(group, preferred: entry)
            }
            if !answered, entry.transport == .ble,
               let classic = selectedGroup?.entries.first(where: {
                   $0.transport == .classic && $0.connected && $0.supported
               })
            {
                await open(classic, remember: false)
            }
        } catch {
            guard self.sessionID == sessionID else { return }
            message = Self.describe(error)
        }
    }

    fileprivate func update(_ state: State, sessionID: UUID) {
        guard self.sessionID == sessionID else { return }
        if state.link == .open { linkWasOpen = true }
        if state.link == .closed {
            if let group = selectedGroup { notificationPolicy.disconnected(group.id) }
            // Values from a closed link are no longer current; the next check reopens or
            // closes it.
            self.state = State(
                link: .closed, closedReason: state.closedReason, driver: state.driver,
                features: state.features, model: state.model, firmware: state.firmware,
                battery: nil, noise: nil)
            return
        }
        self.state = state
        if let group = selectedGroup, state.link == .open {
            if let notification = notificationPolicy.state(state, group: group) {
                notifications.show(notification)
            } else {
                notifications.refresh(DeviceNotificationPolicy.snapshot(
                    group: group, state: state, reason: .connected))
            }
        }
    }

    private func read(_ device: Device, sessionID: UUID) async -> Bool {
        var notes: [String] = []
        var answered = false
        for (feature, read) in [
            ("Battery", { _ = try await device.battery() }),
            ("Noise", { _ = try await device.noise(set: nil) }),
        ] as [(String, () async throws -> Void)] {
            guard self.sessionID == sessionID else { return false }
            do {
                try await read()
                answered = true
            } catch BlueviaError.Failed(.unsupported, _) {
                // The device does not offer it; its section is simply not shown.
            } catch {
                notes.append("\(feature): \(Self.describe(error))")
            }
        }
        if self.sessionID == sessionID, !notes.isEmpty { message = notes.joined(separator: "\n") }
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
        sessionID = UUID()
        notificationPolicy.beginSession()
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
        if on, let group = selectedGroup, group.id == id, let selected,
           state?.battery != nil || state?.noise != nil
        {
            saveAssociation(group, preferred: selected)
        }
    }

    private func saveAssociation(_ group: DeviceGroup, preferred: DeviceEntry) {
        let existing = associations.first { $0.id == group.id }
        let keys = Set((existing?.endpointKeys ?? []) + group.entries.map {
            deviceEndpointKey(transport: $0.transport, id: $0.id)
        })
        let saved = SavedDeviceAssociation(
            id: group.id, endpointKeys: keys.sorted(),
            preferredKey: deviceEndpointKey(transport: preferred.transport, id: preferred.id))
        var updated = associations.filter { $0.id != group.id && keys.isDisjoint(with: $0.endpointKeys) }
        updated.append(saved)
        updated.sort { $0.id < $1.id }
        guard updated != associations else { return }
        guard let encoded = try? JSONEncoder().encode(updated) else { return }
        associations = updated
        UserDefaults.standard.set(encoded, forKey: Self.associationsKey)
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
