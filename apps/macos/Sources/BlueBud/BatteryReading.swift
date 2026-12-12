import BlueviaFFI

struct BatteryReading {
    let percent: UInt8
    let charging: Bool

    init?(part: BatteryPart) {
        guard part.known, part.percent <= 100 else { return nil }
        percent = part.percent
        charging = part.charging == true
    }

    init?(parts: [BatteryPart], fallback: UInt8?) {
        let known = parts.filter { $0.name != "case" && $0.known && $0.percent <= 100 }
        guard let value = known.map(\.percent).min() ?? fallback, value <= 100 else { return nil }
        percent = value
        charging = known.contains { $0.percent == value && $0.charging == true }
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
        return !reading.charging && warned.insert(id).inserted
    }
}
