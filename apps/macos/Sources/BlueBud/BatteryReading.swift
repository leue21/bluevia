import BlueviaFFI

struct BatteryReading: Equatable {
    let percent: UInt8
    let charging: Bool
    /// Lowest level still draining, independent of the summary's charging indicator.
    let drainingPercent: UInt8?

    init?(part: BatteryPart) {
        guard part.known, part.percent <= 100 else { return nil }
        percent = part.percent
        charging = part.charging == true
        drainingPercent = charging ? nil : percent
    }

    init?(parts: [BatteryPart], fallback: UInt8?) {
        let known = parts.filter { $0.name != "case" && $0.known && $0.percent <= 100 }
        guard let value = known.map(\.percent).min() ?? fallback, value <= 100 else { return nil }
        percent = value
        charging = known.contains { $0.charging == true }
        drainingPercent = known.isEmpty ? value : known.filter { $0.charging != true }.map(\.percent).min()
    }

    var symbol: String {
        if charging { return "battery.100.bolt" }
        switch percent {
        case 0..<10: return "battery.0"
        case 10..<38: return "battery.25"
        case 38..<63: return "battery.50"
        case 63..<88: return "battery.75"
        default: return "battery.100"
        }
    }
}

struct LowBatteryAlerts {
    static let key = "lowBatteryAlerts"
    private var warned: Set<String> = []

    mutating func retain(_ connected: Set<String>) {
        warned.formIntersection(connected)
    }

    mutating func shouldNotify(_ id: String, _ reading: BatteryReading) -> Bool {
        guard reading.percent < 20 else {
            warned.remove(id)
            return false
        }
        guard let draining = reading.drainingPercent, draining < 20 else { return false }
        return warned.insert(id).inserted
    }
}
