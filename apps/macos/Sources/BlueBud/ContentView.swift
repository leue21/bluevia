import BlueviaFFI
import SwiftUI

/// Laid out like the macOS Sound menu: a bold title, device rows with a round icon and a
/// battery line, the open device expanded on a lighter background with its sections, and
/// plain menu rows at the bottom.
struct ContentView: View {
    @ObservedObject var model: AppModel
    @State private var showAll = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("BlueBud")
                .font(.headline)
                .padding(.horizontal, 14)
                .padding(.top, 12)
                .padding(.bottom, 6)
            SectionTitle("Devices")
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
                    .padding(.vertical, 2)
            }
            MenuRow("Quit BlueBud") { NSApplication.shared.terminate(nil) }
                .keyboardShortcut("q")
                .padding(.bottom, 6)
        }
        .frame(width: 320, alignment: .top)
        // The window takes the height of what it shows now; without this it keeps the
        // height of the longer device list and centers the shorter view in it.
        .fixedSize(horizontal: false, vertical: true)
        .fitWindowHeight()
        // A full scan the first time; afterwards only macOS's held devices, which is instant.
        .task { if model.groups.isEmpty { await model.refresh() } else { await model.pollHeld() } }
    }

    /// Named devices, connected ones first; unnamed BLE devices only on request.
    private var shown: [DeviceGroup] {
        let named = model.groups.filter { $0.name != nil || $0.contains(model.selected) }
        return showAll ? model.groups : named
    }

    @ViewBuilder
    private var devices: some View {
        let hidden = model.groups.count - shown.count
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(shown) { group in
                    DeviceRow(model: model, group: group)
                    if group.contains(model.selected) && model.expanded {
                        DeviceDetails(model: model)
                    }
                }
                if hidden > 0 || showAll {
                    MenuRow(showAll ? "Hide Unnamed Devices" : "Show \(hidden) Unnamed Devices", secondary: true) {
                        showAll.toggle()
                    }
                }
            }
        }
        .frame(maxHeight: 520)
        .fixedSize(horizontal: false, vertical: shown.count <= 10)
    }
}

// MARK: - Rows

struct DeviceRow: View {
    @ObservedObject var model: AppModel
    let group: DeviceGroup
    @State private var hovering = false

    private var entry: DeviceEntry { group.primary }
    private var isOpen: Bool { group.contains(model.selected) }

    /// A Classic device must be connected: opening an absent one only pages it until the
    /// lookup times out.
    private var openable: Bool { entry.transport == .ble || entry.connected }

    var body: some View {
        Button {
            // Like the Sound menu: the open device folds in and out and stays connected.
            if isOpen {
                withAnimation(.easeInOut(duration: 0.15)) { model.expanded.toggle() }
            } else {
                Task { await model.open(entry) }
            }
        } label: {
            HStack(spacing: 10) {
                ZStack {
                    Circle().fill(isOpen ? Color.accentColor : Color.secondary.opacity(openable ? 0.25 : 0.12))
                    Image(systemName: entry.transport == .classic ? "headphones" : "earbuds")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(isOpen ? Color.white : Color.primary)
                }
                .frame(width: 28, height: 28)
                VStack(alignment: .leading, spacing: 1) {
                    Text(group.name ?? entry.id)
                        .lineLimit(1)
                        .foregroundStyle(openable ? .primary : .secondary)
                        .modifier(FirmwareHover(firmware: isOpen ? model.state?.firmware : nil))
                    if isOpen, let line = batteryLine {
                        line
                    } else {
                        Text(subtitle).font(.caption).foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 4)
                if isOpen && (model.state == nil || model.state?.link == .opening) {
                    ProgressView().controlSize(.small)
                } else {
                    Image(systemName: isOpen && model.expanded ? "chevron.down" : "chevron.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .opacity(hovering || isOpen ? 1 : 0)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 4)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!openable && !isOpen)
        .background(hovering && !isOpen && openable ? Color.primary.opacity(0.08) : Color.clear)
        .onHover { hovering = $0 }
    }

    private var subtitle: String {
        let auto = model.isRemembered(group) ? " · opens automatically" : ""
        switch (entry.transport, group.connected) {
        case (.ble, true) where isOpen && model.state?.link == .closed: return "Reconnecting…"
        case (.ble, true): return "Connected" + auto
        case (.ble, false): return "Nearby"
        case (.classic, true): return "Connected (Bluetooth Classic)" + auto
        case (.classic, false): return "Not connected"
        }
    }

    /// "earbuds 100%  case 86%", like the AirPods line in the Sound menu.
    private var batteryLine: Text? {
        guard let parts = model.state?.battery?.value.parts, !parts.isEmpty else { return nil }
        let buds = parts.filter { $0.name == "left" || $0.name == "right" }
        let others = parts.filter { $0.name != "left" && $0.name != "right" }
        var line = Text("")
        if !buds.isEmpty {
            let known = buds.filter(\.known)
            let level = known.map(\.percent).min().map { "\($0)%" } ?? "–"
            let charging = buds.contains { $0.charging == true }
            line = line + Text(Image(systemName: "earbuds")) + Text(" \(level)\(charging ? " ⚡" : "")  ")
        }
        for part in others {
            let symbol = part.name == "case" ? "earbuds.case" : "battery.100"
            line = line + Text(Image(systemName: symbol)) + Text(" ") + level(of: part) + Text("  ")
        }
        return line.font(.caption).foregroundColor(.secondary)
    }

    private func level(of part: BatteryPart) -> Text {
        if part.known { return Text("\(part.percent)%") }
        if let earlier = part.lastKnownPercent { return Text("\(earlier)%").foregroundColor(.secondary.opacity(0.6)) }
        return Text("–")
    }
}

/// The open device's sections, on a lighter background like an expanded output device.
struct DeviceDetails: View {
    @ObservedObject var model: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if model.offersNoise {
                SectionTitle("Noise Control")
                ForEach(NoiseChoice.all, id: \.mode) { choice in
                    CheckRow(
                        title: choice.title,
                        symbol: choice.symbol,
                        checked: shownNoise == choice.mode,
                        busy: model.settingNoise && model.pendingNoise == choice.mode,
                        disabled: model.settingNoise || model.state?.noise == nil
                    ) {
                        guard choice.mode != model.state?.noise?.value.mode else { return }
                        Task { await model.setNoise(choice.mode) }
                    }
                }
                if let noise = model.state?.noise, noise.value.mode == nil {
                    Text("Reported: \(noise.value.description)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 14)
                }
            }
            if let parts = model.state?.battery?.value.parts, !parts.isEmpty {
                SectionTitle("Battery")
                HStack(spacing: 18) {
                    ForEach(Array(parts.enumerated()), id: \.offset) { _, part in
                        BatteryGauge(part: part)
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 4)
            }
            if let state = model.state {
                SectionTitle("Device Information")
                VStack(spacing: 4) {
                    LabeledContent("Model", value: state.model ?? model.selectedGroup?.name ?? "Unknown")
                        .modifier(FirmwareHover(firmware: state.firmware))
                }
                .font(.caption)
                .foregroundStyle(.secondary)
                .textSelection(.enabled)
                .padding(.horizontal, 14)
                .padding(.vertical, 4)
            }
            Text(linkText)
                .font(.caption2)
                .foregroundStyle(.tertiary)
                .padding(.horizontal, 14)
                .padding(.top, 6)
            if let group = model.selectedGroup {
                CheckRow(
                    title: "Open Automatically When Connected",
                    symbol: "bolt.horizontal.circle",
                    checked: model.isRemembered(group),
                    busy: false,
                    disabled: false
                ) {
                    model.setRemembered(group.id, !model.isRemembered(group))
                }
                .padding(.top, 4)
            }
            MenuRow("Disconnect") { model.close() }
                .padding(.bottom, 4)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.primary.opacity(0.06))
    }

    /// The chosen mode at once; the reported one once confirmed.
    private var shownNoise: NoiseMode? {
        model.pendingNoise ?? model.state?.noise?.value.mode
    }

    private var linkText: String {
        guard let state = model.state else { return "Opening…" }
        let link: String
        switch state.link {
        case .opening: link = "Opening…"
        case .open: link = "Connected"
        case .closed: link = state.closedReason.map { "Closed: \($0)" } ?? "Closed"
        }
        let details = [state.driver].compactMap { $0 }
        let origin = state.noise?.origin == .report ? ["noise mode reported by the device"] : []
        return ([link] + details + origin).joined(separator: " · ")
    }
}

/// A hover popover avoids the system tooltip's initial delay.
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

struct NoiseChoice {
    let mode: NoiseMode
    let title: String
    let symbol: String

    static let all = [
        NoiseChoice(mode: .on, title: "Noise Cancellation", symbol: "person.crop.circle"),
        NoiseChoice(mode: .transparency, title: "Transparency", symbol: "person.wave.2"),
        NoiseChoice(mode: .off, title: "Off", symbol: "circle.slash"),
    ]
}

struct BatteryGauge: View {
    let part: BatteryPart

    var body: some View {
        VStack(spacing: 2) {
            HStack(spacing: 2) {
                Text(level).font(.callout.monospacedDigit())
                    .foregroundStyle(part.known ? .primary : .secondary)
                if part.charging == true {
                    Image(systemName: "bolt.fill").font(.caption2).foregroundStyle(.green)
                }
            }
            Text(caption).font(.caption2).foregroundStyle(.secondary)
        }
        .help(part.known ? "" : "Known only while a bud is in the case")
    }

    private var level: String {
        if part.known { return "\(part.percent)%" }
        if let earlier = part.lastKnownPercent { return "\(earlier)%" }
        return "–"
    }

    private var caption: String {
        let name = part.name?.capitalized ?? "Battery"
        if part.known { return name }
        return part.lastKnownPercent == nil ? "\(name), unknown" : "\(name), earlier"
    }
}

// MARK: - Menu building blocks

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

/// A selectable row with a checkmark column and an icon, like "Listening Mode".
struct CheckRow: View {
    let title: String
    let symbol: String
    let checked: Bool
    let busy: Bool
    let disabled: Bool
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                ZStack {
                    if busy {
                        ProgressView().controlSize(.mini)
                    } else if checked {
                        Image(systemName: "checkmark").font(.callout.weight(.semibold))
                    }
                }
                .frame(width: 16)
                Image(systemName: symbol)
                    .frame(width: 20)
                    .foregroundStyle(.secondary)
                Text(title)
                Spacer()
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 3)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .background(
            RoundedRectangle(cornerRadius: 5)
                .fill(hovering && !disabled ? Color.primary.opacity(0.1) : Color.clear)
                .padding(.horizontal, 5)
        )
        .onHover { hovering = $0 }
    }
}
