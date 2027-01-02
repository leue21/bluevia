import BlueviaFFI

/// Presentation of a logical device resolved by the shared Rust identity layer.
struct DeviceGroup: Identifiable, Equatable {
    let info: DeviceGroupInfo
    var id: String { info.id }
    var name: String? { info.name }
    var entries: [DeviceEntry] { info.entries }
    var connected: Bool { info.connected }
    var label: String { name ?? "Headphones" }
    var connectedAddress: String? {
        address { $0.connected }
    }
    /// Also while the paired device is away.
    var classicAddress: String? { address { _ in true } }

    private func address(where condition: (DeviceEntry) -> Bool) -> String? {
        entries.first { $0.transport == .classic && condition($0) }?.id
            .lowercased().replacingOccurrences(of: ":", with: "-")
    }

    var primary: DeviceEntry {
        entries.first { $0.key == info.primaryKey }!
    }

    var symbol: String { info.headphones ? "headphones" : "earbuds" }

    func contains(_ entry: DeviceEntry) -> Bool {
        entries.contains { $0.isSameEndpoint(as: entry) }
    }

    static func grouped(_ entries: [DeviceEntry], associations: [DeviceAssociation] = []) -> [DeviceGroup] {
        groupDevices(entries: entries, associations: associations).map { DeviceGroup(info: $0) }
    }
}

extension DeviceEntry {
    var key: String { deviceEndpointKey(transport: transport, id: id) }

    func isSameEndpoint(as other: DeviceEntry) -> Bool {
        id == other.id && transport == other.transport
    }
}
