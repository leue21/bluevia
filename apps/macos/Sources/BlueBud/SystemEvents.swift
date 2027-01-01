import CoreAudio
import IOBluetooth

/// Reports when macOS connects or disconnects a Classic device, or its audio outputs or
/// default output change. Only says that something changed; the model then looks itself.
@MainActor
final class SystemEvents: NSObject {
    private let onChange: @MainActor () -> Void
    private var connections: IOBluetoothUserNotification?
    /// Disconnect registrations by device address.
    private var disconnections: [String: IOBluetoothUserNotification] = [:]

    init(onChange: @escaping @MainActor () -> Void) {
        self.onChange = onChange
    }

    /// Call once, on the main thread, whose run loop delivers the events.
    func start() {
        guard connections == nil else { return }
        connections = IOBluetoothDevice.register(
            forConnectNotifications: self, selector: #selector(connected(_:device:)))
        for selector in [kAudioHardwarePropertyDevices, kAudioHardwarePropertyDefaultOutputDevice] {
            var address = AudioObjectPropertyAddress(
                mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal,
                mElement: kAudioObjectPropertyElementMain)
            AudioObjectAddPropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &address, .main) {
                [weak self] _, _ in
                MainActor.assumeIsolated { self?.onChange() }
            }
        }
    }

    @objc private func connected(_ notification: IOBluetoothUserNotification, device: IOBluetoothDevice) {
        if let address = device.addressString, disconnections[address] == nil {
            disconnections[address] = device.register(
                forDisconnectNotification: self, selector: #selector(disconnected(_:device:)))
        }
        onChange()
    }

    @objc private func disconnected(_ notification: IOBluetoothUserNotification, device: IOBluetoothDevice) {
        notification.unregister()
        if let address = device.addressString { disconnections[address] = nil }
        onChange()
    }
}
