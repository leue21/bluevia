import enum BlueviaFFI.NoiseMode
import SwiftUI

struct ContentView: View {
    @ObservedObject var model: AppModel
    @ObservedObject var audio: AudioModel
    @State private var showSaved = false
    @State private var showNearby = false
    @State private var showAll = false
    @AppStorage(LowBatteryAlerts.key) private var alerts = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text("BlueBud").font(.headline)
                Spacer()
                if model.scanning { ProgressView().controlSize(.small) }
                Menu {
                    Toggle("Low Battery Alerts", isOn: $alerts)
                    NoiseShortcutItems(model: model.noiseShortcut)
                    Divider()
                    Link("Request Device Support…", destination: Contribution.supportURL)
                    Link("Device Compatibility…", destination: Contribution.matrixURL)
                    Divider()
                    Button("Check for Updates…") { Task { await UpdateCheck.run() } }
                    Button("About BlueBud") { About.show() }
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
                .menuStyle(.borderlessButton)
                .menuIndicator(.hidden)
                .fixedSize()
                .accessibilityLabel("BlueBud options")
            }
            .padding(.horizontal, 14)
            .padding(.top, 10)
            .padding(.bottom, 4)
            NoiseShortcutRow(model: model.noiseShortcut)
            devices
            if let message = model.message ?? audio.message {
                Text(message)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 6)
            }
            MenuDivider()
            MenuRow(model.scanning ? "Looking for devices…" : "Refresh Devices") {
                Task { await model.refresh() }
            }
            .disabled(model.scanning)
            if model.isMock {
                Text("Demo devices, no Bluetooth")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 14)
            }
            MenuRow("Quit BlueBud") { NSApplication.shared.terminate(nil) }
                .keyboardShortcut("q")
                .padding(.bottom, 6)
        }
        .frame(width: 340, alignment: .top)
        .fixedSize(horizontal: false, vertical: true)
        .fitWindowHeight()
        .task { if model.groups.isEmpty { await model.refresh() } else { await model.pollHeld() } }
    }

    private var devices: some View {
        let connected = model.groups.filter(\.connected)
        let others = model.groups.filter { !$0.connected }
        let saved = others.filter { $0.primary.transport == .classic || model.isRemembered($0) }
        let nearby = others.filter { $0.primary.transport == .ble && !model.isRemembered($0) }
        let named = nearby.filter { $0.name != nil || model.session(in: $0) != nil }
        let shared = audio.shared
        let addresses = Set(connected.compactMap(\.connectedAddress))
        let extra = shared.outputs.filter { !addresses.contains($0.address) }
        return ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if connected.isEmpty && extra.isEmpty {
                    SectionTitle(model.scanning ? "Looking for headphones…" : "No connected devices")
                } else {
                    SectionTitle("Connected")
                    rows(connected)
                    ForEach(extra, id: \.uid) { output in
                        HStack {
                            Text(output.name).lineLimit(1)
                            Spacer()
                            if let reading = BatteryReading(parts: [], fallback: model.headsetLevels[output.address]) {
                                BatteryBadge(reading: reading)
                            }
                            outputButton(output)
                        }
                        .padding(.horizontal, 14)
                        volumeControl(output)
                    }
                }
                if shared.sharing || shared.outputs.count == 2 {
                    MenuDivider()
                    Toggle(isOn: Binding(get: { audio.shared.sharing }, set: { value in
                        if value != audio.shared.sharing { model.toggleSharedAudio() }
                    })) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Shared Audio")
                            if shared.sharing && !shared.active {
                                Text("Managed by macOS").font(.caption).foregroundStyle(.secondary)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .toggleStyle(.switch)
                    .controlSize(.small)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 5)
                }
                if !saved.isEmpty {
                    MenuDivider()
                    disclosure("My Devices", count: saved.count, expanded: $showSaved)
                    if showSaved { rows(saved) }
                }
                if !nearby.isEmpty {
                    disclosure("Nearby", count: nearby.count, expanded: $showNearby)
                    if showNearby {
                        rows(showAll ? nearby : named)
                        if named.count < nearby.count {
                            MenuRow(showAll ? "Hide Unnamed Devices" : "Show Unnamed Devices", secondary: true) {
                                showAll.toggle()
                            }
                        }
                    }
                }
            }
        }
        .frame(maxHeight: 500)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func disclosure(_ title: String, count: Int, expanded: Binding<Bool>) -> some View {
        Button {
            expanded.wrappedValue.toggle()
        } label: {
            HStack {
                Text(title).fontWeight(.medium)
                Spacer()
                Text("\(count)").monospacedDigit()
                Image(systemName: expanded.wrappedValue ? "chevron.down" : "chevron.right").font(.caption)
            }
            .foregroundStyle(.secondary)
            .padding(.horizontal, 14)
            .padding(.vertical, 5)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func rows(_ groups: [DeviceGroup]) -> some View {
        ForEach(groups) { group in
            let output = audio.output(for: group)
            Group {
                if let session = model.session(in: group) {
                    OpenDevice(model: model, session: session, group: group,
                               fallbackLevel: group.connectedAddress.flatMap { model.headsetLevels[$0] },
                               remembered: model.isRemembered(group),
                               alwaysShowsVolume: audio.shared.sharing,
                               output: output.map(outputButton), volume: output.flatMap(volumeControl))
                } else {
                    DeviceRow(group: group, reading: model.reading(for: group),
                              output: output.map(outputButton)) {
                        model.open(group.primary)
                    }
                    if audio.shared.sharing, let output { volumeControl(output) }
                }
            }
            .contextMenu {
                Button("Report Compatibility…") { model.reportCompatibility(group) }
                Link("Request Device Support…", destination: Contribution.supportURL)
            }
        }
    }

    private func outputButton(_ output: AudioOutput) -> OutputButton {
        OutputButton(audio: audio, output: output,
                     routed: audio.shared.routedAddresses.contains(output.address))
    }

    private func volumeControl(_ output: AudioOutput) -> VolumeControl? {
        audio.shared.volumes[output.address].map {
            VolumeControl(audio: audio, output: output, volume: $0)
        }
    }
}

/// An open device: its row and, when expanded, its controls. Observes only its own session.
private struct OpenDevice: View {
    let model: AppModel
    @ObservedObject var session: DeviceSession
    let group: DeviceGroup
    let fallbackLevel: UInt8?
    let remembered: Bool
    let alwaysShowsVolume: Bool
    let output: OutputButton?
    let volume: VolumeControl?

    var body: some View {
        DeviceRow(group: group,
                  reading: BatteryReading(parts: session.batteryParts, fallback: fallbackLevel),
                  isOpen: true, expanded: session.expanded, failed: session.failed,
                  opening: session.info.phase == .opening,
                  firmware: session.state?.firmware, output: output) {
            model.toggle(session)
        }
        if session.expanded || alwaysShowsVolume { volume }
        if session.expanded {
            DeviceDetails(model: model, session: session, group: group, remembered: remembered)
                .id(ObjectIdentifier(session))
        }
    }
}

private struct OutputButton: View {
    let audio: AudioModel
    let output: AudioOutput
    let routed: Bool

    var body: some View {
        let title = "Play only on \(output.name)"
        Button { audio.select(output) } label: {
            Image(systemName: routed ? "speaker.wave.2.fill" : "speaker")
                .foregroundStyle(routed ? Color.accentColor : Color.secondary)
                .frame(width: 28, height: 28)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(title)
        .accessibilityLabel(title)
        .accessibilityValue(routed ? "Active" : "Inactive")
    }
}

private struct VolumeControl: View {
    let audio: AudioModel
    let output: AudioOutput
    let volume: Float

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "speaker.fill")
            Slider(value: Binding(get: { volume }, set: { audio.setVolume($0, on: output) }), in: 0...1)
                .accessibilityLabel("\(output.name) volume")
            Text("\(Int((volume * 100).rounded()))%").monospacedDigit().frame(width: 36, alignment: .trailing)
        }
        .controlSize(.small)
        .font(.caption)
        .foregroundStyle(.secondary)
        .padding(.leading, 50)
        .padding(.trailing, 17)
        .padding(.bottom, 6)
    }
}

private struct DeviceRow: View {
    let group: DeviceGroup
    let reading: BatteryReading?
    var isOpen = false
    var expanded = false
    var failed = false
    var opening = false
    var firmware: String?
    let output: OutputButton?
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        let openable = isOpen || group.primary.transport == .ble || group.primary.connected
        HStack(spacing: 4) {
            Button(action: action) {
                HStack(spacing: 8) {
                    Image(systemName: group.symbol)
                        .foregroundStyle(group.connected ? Color.white : Color.secondary)
                        .frame(width: 28, height: 28)
                        .background(group.connected ? Color.accentColor : Color.secondary.opacity(0.14), in: Circle())
                    Text(group.name ?? group.primary.id)
                        .lineLimit(1)
                        .modifier(FirmwareHover(firmware: firmware))
                    Spacer(minLength: 0)
                    if failed {
                        Image(systemName: "exclamationmark.triangle")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .accessibilityLabel("Couldn’t connect")
                    }
                    if group.connected, let reading {
                        BatteryBadge(reading: reading)
                    }
                    if opening {
                        ProgressView().controlSize(.mini)
                    } else if openable {
                        Image(systemName: expanded ? "chevron.down" : "chevron.right")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                            .frame(width: 12)
                    }
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!openable)
            .help(openable ? "Show or hide device controls" : "Not connected")
            output
        }
        .padding(.leading, 14)
        .padding(.trailing, 10)
        .padding(.vertical, 5)
        .background(hovering && openable ? Color.primary.opacity(0.06) : Color.clear)
        .onHover { hovering = $0 }
    }
}

private struct BatteryBadge: View {
    let reading: BatteryReading
    private var color: Color {
        if reading.charging { return .green }
        if reading.percent < 10 { return .red }
        return reading.percent < 20 ? .yellow : .secondary
    }

    var body: some View {
        HStack(spacing: 4) {
            Text("\(reading.percent)%").monospacedDigit()
            Image(systemName: reading.symbol).foregroundStyle(color)
        }
        .font(.caption)
        .fixedSize()
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Battery \(reading.percent)%\(reading.charging ? ", charging" : "")")
    }
}

private struct DeviceDetails: View {
    let model: AppModel
    @ObservedObject var session: DeviceSession
    let group: DeviceGroup
    let remembered: Bool
    @State private var information = false
    @State private var touch = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let notice = session.notice {
                Text(notice)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if session.failed {
                Button("Try Again") { model.open(session.entry, remember: false) }
                    .controlSize(.small)
            }
            let parts = session.batteryParts
            if parts.contains(where: { $0.known && ["left", "right", "case"].contains($0.name ?? "") }) {
                HStack(spacing: 9) {
                    ForEach(Array(parts.enumerated()), id: \.offset) { _, part in
                        if let reading = BatteryReading(part: part) {
                            HStack(spacing: 3) {
                                Text(part.name?.capitalized ?? "Battery").font(.caption).foregroundStyle(.secondary)
                                BatteryBadge(reading: reading)
                            }
                        }
                    }
                }
            }
            if session.offersNoiseStatus {
                LabeledContent("Noise mode", value: session.state?.noise?.value.description ?? "Unknown")
                    .font(.caption)
                Text("Experimental · Read only").font(.caption).foregroundStyle(.secondary)
            } else if session.offersNoise {
                HStack {
                    Text("Noise Control").font(.caption.weight(.semibold))
                    if session.settingNoise { ProgressView().controlSize(.mini) }
                }
                ModeSelector(
                    label: "Noise Control",
                    choices: [(.on, "Cancellation"), (.transparency, "Transparency"), (.off, "Off")],
                    selection: session.pendingNoise ?? session.state?.noise?.value.mode
                ) { choice in
                    Task { await session.setNoise(choice) }
                }
                .disabled(session.settingNoise || session.state?.noise == nil)
                if let noise = session.state?.noise, noise.value.mode == nil {
                    Text(noise.value.description).font(.caption)
                }
            }
            if session.offersEqualizer || session.offersGestures {
                EarbudSettings(session: session, expanded: $touch)
            }
            Divider()
            DisclosureGroup("Device Information", isExpanded: $information) {
                VStack(alignment: .leading, spacing: 6) {
                    if let state = session.state {
                        LabeledContent("Model", value: state.model ?? group.name ?? "Unknown")
                        if let firmware = state.firmware { LabeledContent("Firmware", value: firmware) }
                        if let driver = state.driver { LabeledContent("Driver", value: driver) }
                    }
                    Toggle("Open automatically when connected", isOn: Binding(
                        get: { remembered },
                        set: { model.setRemembered(group, $0) }
                    ))
                    Button("Report Compatibility…") { model.reportCompatibility(group) }
                    Link("Request Device Support…", destination: Contribution.supportURL)
                    Button("Close Controls") { model.close(session) }
                }
                .padding(.top, 6)
            }
            .font(.caption)
        }
        .onChange(of: information) { _, open in if open { touch = false } }
        .onChange(of: touch) { _, open in if open { information = false } }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 9))
        .padding(.horizontal, 8)
        .padding(.bottom, 4)
    }
}

private struct FirmwareHover: ViewModifier {
    let firmware: String?
    @State private var hovering = false

    func body(content: Content) -> some View {
        content
            .onHover { hovering = $0 && firmware != nil }
            .popover(isPresented: $hovering, arrowEdge: .bottom) {
                if let firmware {
                    Text("Firmware: \(firmware)")
                        .font(.caption)
                        .padding(8)
                }
            }
            .onChange(of: firmware) { _, value in
                if value == nil { hovering = false }
            }
    }
}

struct SectionTitle: View {
    let title: String

    init(_ title: String) {
        self.title = title
    }

    var body: some View {
        Text(title)
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(.secondary)
            .padding(.horizontal, 14)
            .padding(.top, 8)
            .padding(.bottom, 2)
    }
}

struct MenuDivider: View {
    var body: some View {
        Divider().padding(.horizontal, 10).padding(.vertical, 4)
    }
}

/// A plain menu item with the usual hover highlight.
struct MenuRow: View {
    let title: String
    let secondary: Bool
    let action: () -> Void
    @State private var hovering = false
    @Environment(\.isEnabled) private var enabled

    init(_ title: String, secondary: Bool = false, action: @escaping () -> Void) {
        self.title = title
        self.secondary = secondary
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            Text(title)
                .foregroundStyle(secondary || !enabled ? .secondary : .primary)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 14)
                .padding(.vertical, 3)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .background(
            RoundedRectangle(cornerRadius: 5)
                .fill(hovering && enabled ? Color.accentColor : Color.clear)
                .padding(.horizontal, 5)
        )
        .foregroundStyle(hovering && enabled ? Color.white : Color.primary)
        .onHover { hovering = $0 }
    }
}
