import BlueviaFFI
import Foundation
import IOBluetooth

/// Why an action from a shortcut did not work, in words for the user.
enum DeviceActionError: LocalizedError, CustomLocalizedStringResourceConvertible, Equatable {
    case nothingConnected
    case unknownDevice
    case notConnected(String)
    case unreachable(String, String?)
    case noNoiseControl(String)
    case noBattery(String)
    case busy
    case connectInSettings(String)
    case connectFailed(String)
    case failed(String)

    var errorDescription: String? {
        switch self {
        case .nothingConnected: "No headphones are connected."
        case .unknownDevice: "BlueBud doesn’t see this device."
        case .notConnected(let name): "\(name) isn’t connected."
        case .unreachable(let name, let reason):
            "BlueBud couldn’t reach \(name)." + (reason.map { " \($0)" } ?? "")
        case .noNoiseControl(let name): "BlueBud can’t change the noise mode of \(name)."
        case .noBattery(let name): "\(name) doesn’t report its battery level."
        case .busy: "The noise mode is already changing."
        case .connectInSettings(let name): "Connect \(name) in System Settings → Bluetooth."
        case .connectFailed(let name): "\(name) didn’t connect. Check that it is on and nearby."
        case .failed(let reason): reason
        }
    }

    var localizedStringResource: LocalizedStringResource { "\(errorDescription ?? "")" }
}

/// What the keyboard shortcut and Apple's Shortcuts do. Without a given device they act on
/// the one in use: the one playing, else the one opened last, else any connected one.
extension AppModel {
    /// Devices worth offering by name; passing BLE devices are left out.
    var knownGroups: [DeviceGroup] {
        groups.filter { $0.connected || $0.classicAddress != nil || isRemembered($0) }
    }

    /// Connected devices, the one in use first.
    private var byUse: [DeviceGroup] {
        func rank(_ group: DeviceGroup) -> Int {
            if group.connectedAddress.map(audio.shared.routedAddresses.contains) == true { return 0 }
            guard let session = session(in: group) else { return 3 }
            return session === focused ? 1 : 2
        }
        let connected = groups.filter(\.connected).map { (rank($0), $0) }
        return (0...3).flatMap { wanted in connected.filter { $0.0 == wanted }.map(\.1) }
    }

    private func find(_ id: String) throws -> DeviceGroup {
        guard let group = groups.first(where: { $0.id == id }) else { throw DeviceActionError.unknownDevice }
        return group
    }

    /// The connected device `id`, or the one in use; `prefers` picks among several.
    private func target(_ id: String?, prefers: (DeviceGroup) -> Bool) throws -> DeviceGroup {
        if let id {
            let group = try find(id)
            guard group.connected else { throw DeviceActionError.notConnected(group.label) }
            return group
        }
        let connected = byUse
        guard let group = connected.first(where: prefers) ?? connected.first else {
            throw DeviceActionError.nothingConnected
        }
        return group
    }

    /// Opens the device if needed and waits until `condition` holds. Nil when time runs out
    /// although the device is open.
    private func session(in group: DeviceGroup, timeout: TimeInterval,
                         until condition: (DeviceSession) -> Bool) async throws -> DeviceSession? {
        if session(in: group).map(\.failed) ?? true { open(group.primary, remember: false, byHand: false) }
        let deadline = Date(timeIntervalSinceNow: timeout)
        while true {
            // A reconnect replaces the session, so look again each time.
            let session = session(in: group)
            if let session {
                if session.failed { throw DeviceActionError.unreachable(group.label, session.notice) }
                if session.state?.link == .open, condition(session) { return session }
            }
            guard Date() < deadline else {
                if session?.state?.link == .open { return nil }
                throw DeviceActionError.unreachable(group.label, nil)
            }
            try await Task.sleep(nanoseconds: 50_000_000)
        }
    }

    private func noiseSession(_ id: String?, timeout: TimeInterval) async throws -> (DeviceGroup, DeviceSession) {
        await pollHeld()
        let group = try target(id) { session(in: $0)?.offersNoise == true }
        guard let session = try await session(in: group, timeout: timeout, until: {
            // Without noise control there is nothing to wait for.
            !$0.offersNoise || $0.state?.noise != nil
        }), session.offersNoise else { throw DeviceActionError.noNoiseControl(group.label) }
        return (group, session)
    }

    /// Returns the device's name once the device confirmed `mode`.
    func setNoise(_ mode: NoiseMode, on id: String? = nil, timeout: TimeInterval = 10) async throws -> String {
        let (group, session) = try await noiseSession(id, timeout: timeout)
        try await session.changeNoise(mode)
        return group.label
    }

    /// Cancellation, then transparency, then off.
    func switchNoise(timeout: TimeInterval = 10) async throws {
        let (_, session) = try await noiseSession(nil, timeout: timeout)
        let next: NoiseMode = switch session.state?.noise?.value.mode {
        case .on: .transparency
        case .transparency: .off
        case .off, nil: .on
        }
        try await session.changeNoise(next)
    }

    func battery(of id: String? = nil, timeout: TimeInterval = 10) async throws -> (name: String, reading: BatteryReading) {
        await pollHeld()
        let group = try target(id) { reading(for: $0) != nil }
        if reading(for: group) == nil {
            _ = try await session(in: group, timeout: timeout) { _ in self.reading(for: group) != nil }
        }
        guard let reading = reading(for: group) else { throw DeviceActionError.noBattery(group.label) }
        return (group.label, reading)
    }

    /// Asks macOS to connect a paired Classic device and waits until it reports it connected.
    func connect(_ id: String, timeout: TimeInterval = 10) async throws -> String {
        await pollHeld()
        let group = try find(id)
        if group.connected { return group.label }
        guard !isMock, let address = group.classicAddress, let device = IOBluetoothDevice(addressString: address)
        else { throw DeviceActionError.connectInSettings(group.label) }
        guard await ClassicConnection.open(device) else { throw DeviceActionError.connectFailed(group.label) }
        let deadline = Date(timeIntervalSinceNow: timeout)
        while Date() < deadline {
            await pollHeld()
            if groups.contains(where: { $0.id == id && $0.connected }) { return group.label }
            try await Task.sleep(nanoseconds: 250_000_000)
        }
        throw DeviceActionError.connectFailed(group.label)
    }
}

/// One asynchronous connection request, which keeps the main thread free.
@MainActor
private final class ClassicConnection: NSObject {
    private var continuation: CheckedContinuation<Bool, Never>?
    /// IOBluetooth does not retain its target.
    private static var pending: Set<ClassicConnection> = []

    static func open(_ device: IOBluetoothDevice) async -> Bool {
        let request = ClassicConnection()
        pending.insert(request)
        defer { pending.remove(request) }
        return await withCheckedContinuation { continuation in
            request.continuation = continuation
            if device.openConnection(request) != kIOReturnSuccess { request.finish(false) }
        }
    }

    private func finish(_ connected: Bool) {
        continuation?.resume(returning: connected)
        continuation = nil
    }

    @objc func connectionComplete(_ device: IOBluetoothDevice, status: IOReturn) {
        finish(status == kIOReturnSuccess)
    }
}
