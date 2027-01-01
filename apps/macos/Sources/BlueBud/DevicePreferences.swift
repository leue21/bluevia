import BlueviaFFI
import Foundation

/// Opaque endpoint links are stored only in local preferences, never in repository data.
struct SavedDeviceAssociation: Codable, Equatable {
    let id: String
    let endpointKeys: [String]
    let preferredKey: String?

    var binding: DeviceAssociation {
        DeviceAssociation(id: id, endpointKeys: endpointKeys, preferredKey: preferredKey)
    }
}

extension SavedDeviceAssociation {
    init(_ association: DeviceAssociation) {
        self.init(id: association.id, endpointKeys: association.endpointKeys,
                  preferredKey: association.preferredKey)
    }
}

/// Which devices open automatically and which endpoints belong together, kept in
/// UserDefaults. The Rust `DeviceManager` decides what they contain.
struct DevicePreferences {
    private static let rememberedKey = "rememberedDeviceGroups.v1"
    private static let associationsKey = "deviceAssociations.v1"

    private let defaults: UserDefaults
    /// Devices (by group ID) opened automatically when macOS connects them.
    private(set) var remembered: Set<String>
    private(set) var associations: [SavedDeviceAssociation]

    init(defaults: UserDefaults) {
        self.defaults = defaults
        remembered = Set(defaults.stringArray(forKey: Self.rememberedKey) ?? [])
        associations = defaults.data(forKey: Self.associationsKey)
            .flatMap { try? JSONDecoder().decode([SavedDeviceAssociation].self, from: $0) } ?? []
    }

    var binding: ManagerPreferences {
        ManagerPreferences(remembered: remembered.sorted(), associations: associations.map(\.binding))
    }

    mutating func store(_ new: ManagerPreferences) {
        let remembered = Set(new.remembered)
        if remembered != self.remembered {
            self.remembered = remembered
            defaults.set(new.remembered, forKey: Self.rememberedKey)
        }
        let associations = new.associations.map { SavedDeviceAssociation($0) }
        if associations != self.associations, let encoded = try? JSONEncoder().encode(associations) {
            self.associations = associations
            defaults.set(encoded, forKey: Self.associationsKey)
        }
    }
}
