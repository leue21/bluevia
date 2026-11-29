import BlueviaFFI
import SwiftUI

struct ContentView: View {
    @ObservedObject var model: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            header
            Divider()
            if let selected = model.selected {
                DeviceView(model: model, entry: selected)
            } else {
                deviceList
            }
            if let message = model.message {
                Text(message)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Divider()
            HStack {
                if model.isMock {
                    Text("Demo device").font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Quit") { NSApplication.shared.terminate(nil) }
                    .keyboardShortcut("q")
            }
        }
        .padding(12)
        .frame(width: 300, alignment: .top)
        // The window takes the height of what it shows now; without this it keeps the
        // height of the longer device list and centers the device view in it.
        .fixedSize(horizontal: false, vertical: true)
        .fitWindowHeight()
        .task { if model.devices.isEmpty { await model.refresh() } }
    }

    private var header: some View {
        HStack {
            Text("Bluevia").font(.headline)
            Spacer()
            if model.selected != nil {
                Button("Devices") { model.close() }
            } else {
                Button {
                    Task { await model.refresh() }
                } label: {
                    if model.scanning { ProgressView().controlSize(.small) } else { Image(systemName: "arrow.clockwise") }
                }
                .disabled(model.scanning)
                .help("Look for devices for three seconds")
            }
        }
    }

    private var deviceList: some View {
        // Scrolls beyond about twelve rows instead of growing the window.
        ScrollView {
            deviceRows
        }
        .frame(maxHeight: 440)
        .fixedSize(horizontal: false, vertical: model.devices.count <= 12)
    }

    private var deviceRows: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(model.devices, id: \.id) { entry in
                Button {
                    Task { await model.open(entry) }
                } label: {
                    HStack {
                        Image(systemName: entry.transport == .classic ? "headphones" : "dot.radiowaves.left.and.right")
                            .frame(width: 18)
                        VStack(alignment: .leading) {
                            Text(entry.name ?? entry.id).lineLimit(1)
                            if entry.name != nil {
                                Text(entry.id).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                            }
                        }
                        Spacer()
                        if entry.connected {
                            Text("connected").font(.caption2).foregroundStyle(.secondary)
                        }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
    }
}

struct DeviceView: View {
    @ObservedObject var model: AppModel
    let entry: DeviceEntry

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(entry.name ?? entry.id).font(.title3)
            Text(linkText).font(.caption).foregroundStyle(.secondary)
            if let battery = model.state?.battery {
                HStack(spacing: 14) {
                    ForEach(Array(battery.value.parts.enumerated()), id: \.offset) { _, part in
                        VStack {
                            Text(level(part))
                                .font(.body.monospacedDigit())
                                .foregroundStyle(part.known ? .primary : .secondary)
                            Text(part.name?.capitalized ?? "Battery").font(.caption2).foregroundStyle(.secondary)
                            if !part.known {
                                // The case reports its level only while a bud is in it.
                                Text(part.lastKnownPercent == nil ? "unknown" : "earlier")
                                    .font(.caption2)
                                    .foregroundStyle(.tertiary)
                            }
                        }
                        .help(part.known ? "" : "Known only while a bud is in the case")
                        .overlay(alignment: .topTrailing) {
                            if part.charging == true {
                                Image(systemName: "bolt.fill").font(.caption2).offset(x: 8, y: -2)
                            }
                        }
                    }
                }
                origin(battery.origin)
            }
            if model.offersNoise {
                Picker("Noise", selection: noiseBinding) {
                    Text("On").tag(NoiseMode?.some(.on))
                    Text("Transparency").tag(NoiseMode?.some(.transparency))
                    Text("Off").tag(NoiseMode?.some(.off))
                }
                .pickerStyle(.segmented)
                .disabled(model.settingNoise || model.state?.noise == nil)
                if let noise = model.state?.noise {
                    if noise.value.mode == nil {
                        Text("Reported: \(noise.value.description)").font(.caption)
                    }
                    origin(noise.origin)
                }
            }
        }
    }

    /// The level, the last known level of an unknown part, or a dash.
    private func level(_ part: BatteryPart) -> String {
        if part.known { return "\(part.percent)%" }
        if let earlier = part.lastKnownPercent { return "\(earlier)%" }
        return "–"
    }

    private var linkText: String {
        guard let state = model.state else { return "Opening…" }
        let link: String
        switch state.link {
        case .opening: link = "Opening…"
        case .open: link = "Connected"
        case .closed: link = state.closedReason.map { "Closed: \($0)" } ?? "Closed"
        }
        let details = [state.driver, state.model, state.firmware].compactMap { $0 }
        return ([link] + details).joined(separator: " · ")
    }

    /// The picker shows the reported mode; choosing another one sends the change.
    private var noiseBinding: Binding<NoiseMode?> {
        Binding(
            get: { model.state?.noise?.value.mode },
            set: { mode in
                guard let mode, mode != model.state?.noise?.value.mode else { return }
                Task { await model.setNoise(mode) }
            }
        )
    }

    private func origin(_ origin: ValueOrigin) -> some View {
        Text(origin == .report ? "reported by the device" : "read")
            .font(.caption2)
            .foregroundStyle(.tertiary)
    }
}
