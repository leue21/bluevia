/// Which notification is on screen and which wait, when several devices connect at once.
struct DeviceNotificationQueue {
    private(set) var current: DeviceNotification?
    private(set) var waiting: [DeviceNotification] = []

    /// Adds `notification`; true when it is to be shown now. A newer one for the device on
    /// screen replaces it, others wait their turn.
    mutating func add(_ notification: DeviceNotification) -> Bool {
        if current == nil || current?.deviceID == notification.deviceID {
            current = notification
            return true
        }
        let index = waiting.firstIndex {
            $0.deviceID == notification.deviceID
                && ($0.reason == .lowBattery) == (notification.reason == .lowBattery)
        }
        if let index { waiting[index] = notification } else { waiting.append(notification) }
        return false
    }

    /// Fills in late values; true when the one on screen changed.
    mutating func refresh(_ notification: DeviceNotification) -> Bool {
        func filled(_ old: DeviceNotification) -> DeviceNotification {
            guard old.deviceID == notification.deviceID, old.reason != .lowBattery else { return old }
            return DeviceNotification(
                deviceID: old.deviceID, name: notification.name, subtitle: notification.subtitle,
                symbol: notification.symbol, batteryPercent: notification.batteryPercent, reason: old.reason)
        }
        waiting = waiting.map(filled)
        guard let current else { return false }
        let updated = filled(current)
        self.current = updated
        return updated != current
    }

    /// The current one's time is over; returns the next to show.
    mutating func next() -> DeviceNotification? {
        current = waiting.isEmpty ? nil : waiting.removeFirst()
        return current
    }
}
