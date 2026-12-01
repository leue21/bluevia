import BlueviaFFI
import XCTest
@testable import BlueBud

final class DeviceGroupTests: XCTestCase {
    private func entry(
        _ id: String, _ name: String?, _ transport: Transport,
        connected: Bool = false, supported: Bool = true
    ) -> DeviceEntry {
        DeviceEntry(id: id, name: name, transport: transport, connected: connected, supported: supported, rssi: nil, driver: transport == .classic ? (name?.hasPrefix("WH-") == true ? "sony" : "opo") : nil)
    }

    func testSonyAliasJoinsClassicRowAndKeepsClassicControls() {
        let classic = entry("classic", "WH-1000XM5", .classic, connected: true)
        let ble = entry("ble", "LE_WH-1000XM5", .ble, connected: true)
        for entries in [[classic, ble], [ble, classic]] {
            let groups = DeviceGroup.grouped(entries)
            XCTAssertEqual(groups.count, 1)
            XCTAssertEqual(groups[0].id, deviceEndpointKey(transport: .classic, id: "classic"))
            XCTAssertEqual(groups[0].name, "WH-1000XM5")
            XCTAssertEqual(groups[0].primary, classic)
            XCTAssertTrue(groups[0].connected)
            XCTAssertTrue(groups[0].contains(ble))
            XCTAssertTrue(groups[0].contains(classic))
        }
    }

    func testSonyAliasAloneKeepsItsOriginalName() {
        let ble = entry("ble", "LE_WH-1000XM5", .ble)
        let groups = DeviceGroup.grouped([ble])
        XCTAssertEqual(groups.count, 1)
        XCTAssertEqual(groups[0].name, "LE_WH-1000XM5")
        XCTAssertEqual(groups[0].primary, ble)
    }

    func testUnrelatedLEPrefixesAndAmbiguousPeersAreNotMerged() {
        let unrelated = DeviceGroup.grouped([
            entry("classic", "Keyboard", .classic),
            entry("ble", "LE_Keyboard", .ble),
        ])
        XCTAssertEqual(unrelated.count, 2)
        let ambiguous = DeviceGroup.grouped([
            entry("first", "WH-1000XM5", .classic),
            entry("second", "WH-1000XM5", .classic),
            entry("ble", "LE_WH-1000XM5", .ble),
        ])
        XCTAssertEqual(ambiguous.count, 3)
        XCTAssertEqual(ambiguous.first { $0.name == "LE_WH-1000XM5" }?.entries.count, 1)
    }

    func testSavedEndpointAssociationSurvivesANameChange() throws {
        let classic = entry("classic", "WH-1000XM5", .classic, connected: true)
        let ble = entry("ble", "renamed", .ble)
        let key = deviceEndpointKey(transport: classic.transport, id: classic.id)
        let saved = SavedDeviceAssociation(id: key, endpointKeys: [key, deviceEndpointKey(transport: ble.transport, id: ble.id)], preferredKey: key)
        let restored = try JSONDecoder().decode(SavedDeviceAssociation.self, from: JSONEncoder().encode(saved))
        let groups = DeviceGroup.grouped([classic, ble], associations: [restored.binding])
        XCTAssertEqual(groups.count, 1)
        XCTAssertEqual(groups[0].id, key)
        XCTAssertEqual(groups[0].primary, classic)
    }

    func testSameNamedUnitsAreSeparateWithoutAliasEvidence() {
        let groups = DeviceGroup.grouped([entry("one", "Earbuds", .ble), entry("two", "Earbuds", .ble)])
        XCTAssertEqual(groups.count, 2)
        XCTAssertNotEqual(groups[0].id, groups[1].id)
    }

    func testExistingOpoPreferenceAndUnnamedDevicesStayIntact() {
        let ble = entry("ble", "OnePlus Nord Buds 4", .ble, connected: true)
        let classic = entry("classic", "OnePlus Nord Buds 4", .classic, connected: true)
        let groups = DeviceGroup.grouped([
            classic, ble, entry("unnamed", nil, .ble),
            entry("unsupported", "Other", .classic, supported: false),
        ])
        XCTAssertEqual(groups.count, 2)
        XCTAssertEqual(groups.first { $0.name != nil }?.primary, ble)
        XCTAssertEqual(groups.first { $0.name == nil }?.id, deviceEndpointKey(transport: .ble, id: "unnamed"))
    }
}
