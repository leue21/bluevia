import AppKit
import BlueviaFFI

/// What the menu bar shows.
struct MenuStatus: Equatable {
    var connected = false
    var battery: BatteryReading?
}

/// Tells the model on the main actor that the manager changed. Changes that arrive before
/// the model looked count once.
private final class ChangeRelay: ManagerListener, @unchecked Sendable {
    @MainActor weak var model: AppModel?
    private let lock = NSLock()
    private var pending = false

    func onChange() {
        guard lock.withLock({
            defer { pending = true }
            return !pending
        }) else { return }
        Task { @MainActor in
            lock.withLock { pending = false }
            model?.sync()
        }
    }
}

/// Presents what the shared Rust `DeviceManager` decides (which devices are open, retried
/// and grouped) and adds what belongs to the app: notifications, audio, the menu bar status
/// and stored preferences.
@MainActor
final class AppModel: ObservableObject {
    @Published private(set) var groups: [DeviceGroup] = []
    /// The open devices, at most one session per group.
    @Published private(set) var sessions: [DeviceSession] = []
    @Published private(set) var scanning = false
    @Published private(set) var message: String?
    @Published private(set) var preferences: DevicePreferences
    /// Battery levels macOS caches, by Bluetooth address.
    @Published private(set) var headsetLevels: [String: UInt8] = [:]
    @Published private(set) var menu = MenuStatus()

    let isMock: Bool
    let audio: AudioModel
    let noiseShortcut: NoiseShortcut
    private let bluevia: BlueviaProtocol?
    private let manager: DeviceManagerProtocol?
    private let defaults: UserDefaults
    /// The session opened or expanded last by hand.
    private(set) weak var focused: DeviceSession?
    private var poller: Task<Void, Never>?
    private var polling: Task<Void, Never>?
    private var requestedPoll: Task<Void, Never>?
    private var events: SystemEvents?
    private var notificationPolicy = DeviceNotificationPolicy()
    private var lowBatteryAlerts = LowBatteryAlerts()
    private let notifications: DeviceNotificationPresenter?

    /// Discovery and battery refreshes share this interval. System events trigger discovery
    /// at once; BLE connections are only found here.
    private static let pollInterval: UInt64 = 5_000_000_000

    convenience init() {
        let isMock = ProcessInfo.processInfo.arguments.contains("--mock")
            || ProcessInfo.processInfo.environment["BLUEVIA_MOCK"] == "1"
        // Demo devices stay out of the real preferences.
        let defaults = isMock ? UserDefaults(suiteName: "app.bluebud.demo") ?? .standard : .standard
        do {
            self.init(bluevia: isMock ? try Bluevia.mock() : try Bluevia.native(), isMock: isMock,
                      defaults: defaults, notifications: DeviceNotificationPresenter())
        } catch {
            self.init(bluevia: nil, isMock: isMock, notifications: nil)
            message = DeviceSession.describe(error)
        }
        startPolling()
    }

    /// Does nothing on its own until `startPolling`.
    init(bluevia: BlueviaProtocol?, isMock: Bool, defaults: UserDefaults = .standard,
         notifications: DeviceNotificationPresenter?, retryDelay: TimeInterval = 3) {
        self.notifications = notifications
        self.bluevia = bluevia
        self.isMock = isMock
        self.defaults = defaults
        audio = AudioModel(defaults: defaults)
        noiseShortcut = NoiseShortcut(defaults: defaults)
        let preferences = DevicePreferences(defaults: defaults)
        self.preferences = preferences
        let relay = ChangeRelay()
        manager = bluevia?.manager(preferences: preferences.binding, listener: relay,
                                   retryDelayMs: UInt64(retryDelay * 1000))
        relay.model = self
        audio.onChange = { [weak self] in self?.updateMenu() }
        NotificationCenter.default.addObserver(self, selector: #selector(stopSharingOnQuit(_:)),
                                               name: NSApplication.willTerminateNotification, object: nil)
    }

    deinit {
        poller?.cancel()
    }

    private func startPolling() {
        noiseShortcut.action = { [weak self] in self?.switchNoiseByShortcut() }
        noiseShortcut.activate()
        if !isMock {
            events = SystemEvents { [weak self] in self?.pollSoon() }
            events?.start()
        }
        poller = Task { [weak self] in
            while !Task.isCancelled {
                await self?.pollHeld()
                try? await Task.sleep(nanoseconds: Self.pollInterval)
            }
        }
    }

    @objc private func stopSharingOnQuit(_ notification: Notification) {
        audio.endSession()
    }

    // MARK: Lookup

    func session(in group: DeviceGroup) -> DeviceSession? {
        sessions.first { group.contains($0.entry) }
    }

    func group(of session: DeviceSession) -> DeviceGroup? {
        groups.first { $0.contains(session.entry) }
    }

    func reading(for group: DeviceGroup) -> BatteryReading? {
        BatteryReading(parts: session(in: group)?.batteryParts ?? [],
                       fallback: group.connectedAddress.flatMap { headsetLevels[$0] })
    }

    // MARK: Listing

    /// Scans for three seconds and asks macOS what it holds. Connects to nothing itself.
    func refresh() async {
        guard let manager, !scanning else { return }
        scanning = true
        defer { scanning = false }
        if !isMock { audio.refresh(requested: true) }
        do {
            try await manager.scan(windowMs: 3000)
            message = nil
        } catch {
            message = DeviceSession.describe(error)
        }
        await pollHeld()
    }

    /// Lets the manager look at what macOS holds and open remembered devices that just
    /// connected. Overlapping calls share one pass.
    func pollHeld() async {
        if let polling { return await polling.value }
        // The pass ends itself: whoever waited for it must not find it again.
        let pass = Task {
            await poll()
            polling = nil
        }
        polling = pass
        await pass.value
    }

    /// Looks again shortly after a system event. A burst of events, as when a headset
    /// connects, causes one look, and one that began before the event does not count.
    func pollSoon() {
        guard requestedPoll == nil else { return }
        requestedPoll = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 200_000_000)
            guard let self else { return }
            self.requestedPoll = nil
            await self.polling?.value
            await self.pollHeld()
        }
    }

    private func poll() async {
        if !isMock { audio.refresh() }
        guard let bluevia, let manager, (try? await manager.poll()) != nil else { return }
        sync()
        for notification in notificationPolicy.connections(groups) {
            notifications?.show(notification)
        }
        let addresses = Set(groups.compactMap(\.connectedAddress))
            .union(audio.shared.outputs.compactMap(\.bluetoothAddress))
        // An unavailable cached reading must not interrupt discovery or control sessions.
        let levels = addresses.isEmpty
            ? [:] : (try? await bluevia.cachedHeadsetBatteries(addresses: Array(addresses))) ?? [:]
        if levels != headsetLevels { headsetLevels = levels }
        alertLowBatteries()
        updateMenu()
    }

    /// Takes over the manager's groups, sessions and preferences.
    fileprivate func sync() {
        guard let manager else { return }
        let overview = manager.overview()
        let resolved = overview.groups.map { DeviceGroup(info: $0) }
        let previous = sessions
        var current: [DeviceSession] = []
        for info in overview.sessions {
            let session: DeviceSession
            if let known = previous.first(where: { $0.id == info.id }) {
                session = known
                session.update(info)
            } else {
                let replaced = previous.first { $0.id == info.replaces }
                // Of several devices opened automatically only the first one unfolds.
                let unfolds = !info.automatic || !(previous + current).contains(where: \.expanded)
                session = DeviceSession(info: info, expanded: replaced?.expanded ?? unfolds)
                session.onChange = { [weak self] in self?.changed($0) }
                session.savedCurves = SavedCurves(defaults: defaults)
                if let replaced, replaced === focused { focused = session }
            }
            if !session.attached, let device = manager.device(session: info.id) {
                session.attach(device)
            }
            current.append(session)
        }
        for ended in previous where !current.contains(where: { $0 === ended }) {
            if let group = group(of: ended) { notificationPolicy.endSession(group.id) }
            ended.close()
        }
        if resolved != groups { groups = resolved }
        if !current.elementsEqual(previous, by: ===) { sessions = current }
        if overview.preferences != preferences.binding { preferences.store(overview.preferences) }
        updateMenu()
    }

    private func alertLowBatteries() {
        guard defaults.bool(forKey: LowBatteryAlerts.key) else { return }
        let connected = groups.filter(\.connected)
        lowBatteryAlerts.retain(Set(connected.map(\.id)))
        for group in connected {
            guard let reading = reading(for: group),
                  lowBatteryAlerts.shouldNotify(group.id, reading),
                  let draining = reading.drainingPercent else { continue }
            notifications?.show(DeviceNotification(
                deviceID: group.id, name: group.name ?? "Headphones", subtitle: "Low Battery",
                symbol: "battery.25", batteryPercent: Int(draining), reason: .lowBattery))
        }
    }

    // MARK: Open devices

    /// Opens `entry` beside the devices already open. Opening by hand remembers the device
    /// for automatic opening; trying a failed one again (`remember: false`) does not. Opening
    /// for a shortcut (`byHand: false`) neither unfolds the device nor makes it the focused one.
    func open(_ entry: DeviceEntry, remember: Bool = true, byHand: Bool = true) {
        guard let manager else { return }
        let id = manager.open(entry: entry, remember: remember)
        sync()
        guard let session = sessions.first(where: { $0.id == id }) else { return }
        session.expanded = byHand
        if byHand { focused = session }
    }

    func toggle(_ session: DeviceSession) {
        session.expanded.toggle()
        if session.expanded { focused = session }
    }

    /// Closes the device's controls; Bluetooth audio stays connected.
    func close(_ session: DeviceSession) {
        manager?.close(session: session.id)
        sync()
    }

    private func changed(_ session: DeviceSession) {
        defer { updateMenu() }
        guard let state = session.state, let group = group(of: session) else { return }
        switch state.link {
        case .opening: break
        case .closed: notificationPolicy.disconnected(group.id)
        case .open:
            if let notification = notificationPolicy.state(state, group: group) {
                notifications?.show(notification)
            } else {
                notifications?.refresh(DeviceNotificationPolicy.snapshot(
                    group: group, state: state, reason: .connected))
            }
        }
    }

    private func updateMenu() {
        let connected = groups.filter(\.connected)
        let open = connected.filter { session(in: $0) != nil }
        let playing = open.filter { group in
            group.connectedAddress.map(audio.shared.routedAddresses.contains) == true
        }
        // The device in use counts; among several, the one that runs out first.
        func lowest(_ groups: [DeviceGroup]) -> BatteryReading? {
            groups.compactMap(reading(for:)).min { $0.percent < $1.percent }
        }
        let status = MenuStatus(connected: !connected.isEmpty, battery: lowest(playing) ?? lowest(open))
        if status != menu { menu = status }
    }

    // MARK: Actions

    func toggleSharedAudio() {
        audio.toggleSharing(selectedAddress: focused.flatMap(group(of:))?.connectedAddress)
    }

    /// The confirmed change shows its own notification; a failure has to say why.
    private func switchNoiseByShortcut() {
        Task {
            do {
                try await switchNoise()
            } catch DeviceActionError.busy {
                // Pressed again before the device answered.
            } catch {
                notifications?.show(DeviceNotification(
                    deviceID: "shortcut", name: "Noise mode not changed",
                    subtitle: DeviceSession.describe(error), symbol: "exclamationmark.triangle",
                    batteryPercent: nil, reason: .problem))
            }
        }
    }

    func reportCompatibility(_ group: DeviceGroup) {
        var entry = group.primary
        if let session = session(in: group),
           let current = group.entries.first(where: { $0.isSameEndpoint(as: session.entry) }) {
            entry = current
            if let driver = session.state?.driver { entry.driver = driver }
        }
        let volume = audio.output(for: group).map { audio.shared.volumes[$0.address] != nil }
        let snapshot = diagnosticReport(
            entry: entry, mock: isMock, batteryReading: reading(for: group) == nil ? nil : true,
            volumeControl: volume)
        Contribution.show(snapshot: snapshot, localName: group.name ?? "Unnamed device")
    }

    func isRemembered(_ group: DeviceGroup) -> Bool {
        preferences.remembered.contains(group.id)
    }

    func setRemembered(_ group: DeviceGroup, _ on: Bool) {
        manager?.setRemembered(group: group.id, on: on)
        sync()
    }
}
