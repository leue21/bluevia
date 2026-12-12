import BlueviaFFI

/// Event decisions are independent of panel timing and never send device commands.
struct DeviceNotificationPolicy {
    private var connected: Set<String>?
    private var announced: Set<String> = []
    private var lastNoise: NoiseMode?
    private var sessionReady = false

    mutating func beginSession() {
        lastNoise = nil
        sessionReady = false
    }

    mutating func disconnected(_ deviceID: String) {
        announced.remove(deviceID)
        lastNoise = nil
        sessionReady = false
    }

    mutating func connections(_ groups: [DeviceGroup]) -> [DeviceNotification] {
        let current = Set(groups.filter(\.connected).map(\.id))
        defer { connected = current }
        guard let previous = connected else { return [] }
        announced.formIntersection(current)
        return groups.compactMap { group in
            guard group.connected, !previous.contains(group.id),
                  group.entries.contains(where: { $0.transport == .classic && $0.connected && $0.supported }),
                  announced.insert(group.id).inserted else { return nil }
            return Self.snapshot(group: group, state: nil, reason: .connected)
        }
    }

    mutating func state(_ state: State, group: DeviceGroup) -> DeviceNotification? {
        guard state.link == .open else { return nil }
        let mode = state.noise?.value.mode
        let changed = mode != nil && lastNoise != nil && mode != lastNoise
        if let mode { lastNoise = mode }
        // A successful feature reply confirms the control connection, including BLE.
        if (state.battery != nil || state.noise != nil), !sessionReady {
            sessionReady = true
            if announced.insert(group.id).inserted {
                return Self.snapshot(group: group, state: state, reason: .connected)
            }
        }
        return changed ? Self.snapshot(group: group, state: state, reason: .noiseChanged) : nil
    }

    static func snapshot(group: DeviceGroup, state: State?, reason: DeviceNotification.Reason)
        -> DeviceNotification
    {
        let name = group.name ?? state?.model ?? "Headphones"
        let percent = state?.battery?.value.parts
            .filter { $0.known && $0.name != "case" && $0.percent <= 100 }
            .map { Int($0.percent) }.min()
        let subtitle: String
        switch state?.noise?.value.mode {
        case .on: subtitle = "Noise Cancellation"
        case .transparency: subtitle = "Transparency"
        case .off: subtitle = "Noise Control Off"
        case nil: subtitle = "Connected"
        }
        return DeviceNotification(
            deviceID: group.id, name: name, subtitle: subtitle,
            symbol: name.hasPrefix("WH-") ? "headphones" : "earbuds",
            batteryPercent: percent, reason: reason)
    }
}
