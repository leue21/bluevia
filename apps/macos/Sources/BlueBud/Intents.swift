import AppIntents
import BlueviaFFI

// Apple's Shortcuts finds these through metadata that build.sh extracts into the bundle.

enum NoiseModeOption: String, AppEnum {
    case cancellation, transparency, off

    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Noise Mode"
    static let caseDisplayRepresentations: [NoiseModeOption: DisplayRepresentation] = [
        .cancellation: "Noise Cancellation",
        .transparency: "Transparency",
        .off: "Off",
    ]

    var mode: NoiseMode {
        switch self {
        case .cancellation: .on
        case .transparency: .transparency
        case .off: .off
        }
    }
}

struct HeadphonesEntity: AppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Headphones"
    static let defaultQuery = HeadphonesQuery()

    let id: String
    let name: String

    var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(name)") }
}

struct HeadphonesQuery: EntityStringQuery {
    @Dependency private var model: AppModel

    func entities(for identifiers: [String]) async throws -> [HeadphonesEntity] {
        await all().filter { identifiers.contains($0.id) }
    }

    func entities(matching string: String) async throws -> [HeadphonesEntity] {
        await all().filter { $0.name.localizedCaseInsensitiveContains(string) }
    }

    func suggestedEntities() async throws -> [HeadphonesEntity] {
        await all()
    }

    @MainActor
    private func all() async -> [HeadphonesEntity] {
        await model.pollHeld()
        return model.knownGroups.map { HeadphonesEntity(id: $0.id, name: $0.label) }
    }
}

struct SetNoiseModeIntent: AppIntent {
    static let title: LocalizedStringResource = "Set Noise Mode"
    static let description = IntentDescription(
        "Switches headphones between noise cancellation, transparency and off. Without a device, it changes the headphones in use.")

    @Parameter(title: "Mode") var mode: NoiseModeOption
    @Parameter(title: "Headphones") var headphones: HeadphonesEntity?
    @Dependency private var model: AppModel

    static var parameterSummary: some ParameterSummary {
        Summary("Set noise mode to \(\.$mode)") { \.$headphones }
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        _ = try await model.setNoise(mode.mode, on: headphones?.id)
        return .result()
    }
}

struct GetBatteryIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Headphone Battery"
    static let description = IntentDescription(
        "Returns the battery level in percent, for earbuds the lower one. Without a device, it reads the headphones in use.")

    @Parameter(title: "Headphones") var headphones: HeadphonesEntity?
    @Dependency private var model: AppModel

    static var parameterSummary: some ParameterSummary {
        Summary("Get the battery level of \(\.$headphones)")
    }

    @MainActor
    func perform() async throws -> some IntentResult & ReturnsValue<Int> & ProvidesDialog {
        let (name, reading) = try await model.battery(of: headphones?.id)
        let percent = Int(reading.percent)
        return .result(value: percent,
                       dialog: reading.charging ? "\(name): \(percent)%, charging" : "\(name): \(percent)%")
    }
}

struct ConnectHeadphonesIntent: AppIntent {
    static let title: LocalizedStringResource = "Connect Headphones"
    static let description = IntentDescription("Connects paired Bluetooth headphones to this Mac.")

    @Parameter(title: "Headphones") var headphones: HeadphonesEntity
    @Dependency private var model: AppModel

    static var parameterSummary: some ParameterSummary {
        Summary("Connect \(\.$headphones)")
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        _ = try await model.connect(headphones.id)
        return .result()
    }
}

struct BlueBudShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(intent: SetNoiseModeIntent(),
                    phrases: ["Set noise mode with \(.applicationName)",
                              "Turn on \(\.$mode) with \(.applicationName)"],
                    shortTitle: "Set Noise Mode", systemImageName: "headphones")
        AppShortcut(intent: GetBatteryIntent(),
                    phrases: ["Get headphone battery with \(.applicationName)"],
                    shortTitle: "Headphone Battery", systemImageName: "battery.75")
        AppShortcut(intent: ConnectHeadphonesIntent(),
                    phrases: ["Connect headphones with \(.applicationName)"],
                    shortTitle: "Connect Headphones", systemImageName: "link")
    }
}
