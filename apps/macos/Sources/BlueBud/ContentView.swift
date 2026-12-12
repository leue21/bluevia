import enum BlueviaFFI.NoiseMode
import SwiftUI

struct ContentView: View {
    @ObservedObject var model: AppModel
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
                    Divider()
                    Link("Request Device Support…", destination: Contribution.supportURL)
                    Link("Device Compatibility…", destination: Contribution.matrixURL)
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
            devices
            if let message = model.message {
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
                Text("Demo device, no Bluetooth")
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
        let named = nearby.filter { $0.name != nil || $0.contains(model.selected) }
        let audio = model.sharedAudio
        let addresses = Set(connected.compactMap(\.connectedAddress))
        let extra = audio.outputs.filter { !addresses.contains($0.address) }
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
                            OutputButton(model: model, output: output)
                        }
                        .padding(.horizontal, 14)
                        VolumeControl(model: model, output: output)
                    }
                }
                if audio.sharing || audio.outputs.count == 2 {
                    MenuDivider()
                    Toggle(isOn: Binding(get: { model.sharedAudio.sharing }, set: { value in
                        if value != model.sharedAudio.sharing { model.toggleSharedAudio() }
                    })) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Shared Audio")
                            if audio.sharing && !audio.active {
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
            let expanded = group.contains(model.selected) && model.expanded
            let output = model.sharedAudio.outputs.first { $0.address == group.connectedAddress }
            DeviceRow(model: model, group: group, output: output)
                .contextMenu {
                    Button("Report Compatibility…") { model.reportCompatibility(group) }
                    Link("Request Device Support…", destination: Contribution.supportURL)
                }
            if let output, expanded || model.sharedAudio.sharing {
                VolumeControl(model: model, output: output)
            }
            if expanded { DeviceDetails(model: model) }
        }
    }
}

private struct OutputButton: View {
    @ObservedObject var model: AppModel
    let output: AudioOutput

    var body: some View {
        let routed = model.sharedAudio.routedAddresses.contains(output.address)
        let title = "Play only on \(output.name)"
        Button { model.selectOutput(output) } label: {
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
    @ObservedObject var model: AppModel
    let output: AudioOutput

    var body: some View {
        if let volume = model.sharedAudio.volumes[output.address] {
            HStack(spacing: 8) {
                Image(systemName: "speaker.fill")
                Slider(value: Binding(get: { volume }, set: { model.setVolume($0, on: output) }), in: 0...1)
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
}

private struct DeviceRow: View {
    @ObservedObject var model: AppModel
    let group: DeviceGroup
    let output: AudioOutput?
    @State private var hovering = false

    var body: some View {
        let entry = group.primary
        let selected = group.contains(model.selected)
        let openable = selected || entry.transport == .ble || entry.connected
        HStack(spacing: 4) {
            Button {
                if selected {
                    model.expanded.toggle()
                } else {
                    Task { await model.open(entry) }
                }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: entry.driver == "sony" && entry.name?.hasPrefix("WH-") == true ? "headphones" : "earbuds")
                        .foregroundStyle(group.connected ? Color.white : Color.secondary)
                        .frame(width: 28, height: 28)
                        .background(group.connected ? Color.accentColor : Color.secondary.opacity(0.14), in: Circle())
                    Text(group.name ?? entry.id)
                        .lineLimit(1)
                        .modifier(FirmwareHover(firmware: selected ? model.state?.firmware : nil))
                    Spacer(minLength: 0)
                    if group.connected, let reading = model.reading(for: group) {
                        BatteryBadge(reading: reading)
                    }
                    if selected && model.state?.link == .opening {
                        ProgressView().controlSize(.mini)
                    } else if openable {
                        Image(systemName: selected && model.expanded ? "chevron.down" : "chevron.right")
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
            if let output { OutputButton(model: model, output: output) }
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
    @ObservedObject var model: AppModel
    @State private var information = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if model.offersNoise {
                HStack {
                    Text("Noise Control").font(.caption.weight(.semibold))
                    if model.settingNoise { ProgressView().controlSize(.mini) }
                }
                Picker("Noise Control", selection: Binding(
                    get: { model.pendingNoise ?? model.state?.noise?.value.mode },
                    set: { choice in
                        guard let choice, choice != model.state?.noise?.value.mode else { return }
                        Task { await model.setNoise(choice) }
                    }
                )) {
                    Text("Cancellation").tag(NoiseMode.on as NoiseMode?)
                    Text("Transparency").tag(NoiseMode.transparency as NoiseMode?)
                    Text("Off").tag(NoiseMode.off as NoiseMode?)
                }
                .labelsHidden()
                .frame(maxWidth: .infinity)
                .pickerStyle(.segmented)
                .controlSize(.small)
                .disabled(model.settingNoise || model.state?.noise == nil)
                if let noise = model.state?.noise, noise.value.mode == nil {
                    Text(noise.value.description).font(.caption)
                }
            }
            if let parts = model.state?.battery?.value.parts,
               parts.contains(where: { $0.known && ["left", "right", "case"].contains($0.name ?? "") }) {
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
            DisclosureGroup("Device Information", isExpanded: $information) {
                VStack(alignment: .leading, spacing: 6) {
                    if let state = model.state {
                        LabeledContent("Model", value: state.model ?? model.selectedGroup?.name ?? "Unknown")
                        if let firmware = state.firmware { LabeledContent("Firmware", value: firmware) }
                        if let driver = state.driver { LabeledContent("Driver", value: driver) }
                        if let reason = state.closedReason { Text(reason) }
                    }
                    if let group = model.selectedGroup {
                        Toggle("Open automatically when connected", isOn: Binding(
                            get: { model.isRemembered(group) },
                            set: { model.setRemembered(group.id, $0) }
                        ))
                    }
                    if let group = model.selectedGroup {
                        Button("Report Compatibility…") { model.reportCompatibility(group) }
                    }
                    Link("Request Device Support…", destination: Contribution.supportURL)
                    Button("Close Controls") { model.close() }
                }
                .padding(.top, 6)
            }
            .font(.caption)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 9)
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
