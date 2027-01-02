import SwiftUI
import struct BlueviaFFI.Gesture

/// Native segmented controls can lose their accent when the menu window isn't key.
struct ModeSelector<Value: Hashable>: View {
    let label: String
    let choices: [(Value, String)]
    let selection: Value?
    let select: (Value) -> Void

    var body: some View {
        HStack(spacing: 0) {
            ForEach(choices, id: \.0) { value, title in
                let selected = selection == value
                Button {
                    if !selected { select(value) }
                } label: {
                    Text(title)
                        .font(.system(size: 12, weight: selected ? .semibold : .regular))
                        .lineLimit(1)
                        .minimumScaleFactor(0.9)
                        .foregroundStyle(selected ? Color.white : Color.primary)
                        .frame(maxWidth: .infinity, minHeight: 22)
                        .background(selected ? Color(red: 0.02, green: 0.39, blue: 0.86) : .clear,
                                    in: RoundedRectangle(cornerRadius: 5))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
        .padding(2)
        .background(Color.primary.opacity(0.1), in: RoundedRectangle(cornerRadius: 7))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(label)
    }
}

struct EarbudSettings: View {
    @ObservedObject var session: DeviceSession
    @Binding var expanded: Bool

    var body: some View {
        if session.offersEqualizer {
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text("Equalizer").font(.caption.weight(.semibold))
                    Spacer()
                    refresh(.equalizer(nil), label: "Refresh equalizer")
                }
                if let eq = session.equalizer, let curve = eq.curve {
                    CurveEqualizer(session: session, equalizer: eq, curve: curve)
                } else if let eq = session.equalizer {
                    ModeSelector(
                        label: "Equalizer",
                        choices: eq.presets.enumerated().map { (UInt8($0.offset), $0.element) },
                        selection: session.pendingPreset ?? eq.current
                    ) { target in
                        Task { await session.loadSetting(.equalizer(.preset(index: target))) }
                    }
                    .disabled(session.loadingSetting != nil)
                } else if session.equalizerError == nil {
                    Text("Reading the equalizer…").foregroundStyle(.secondary)
                }
                if let error = session.equalizerError {
                    Text("Equalizer unavailable. Refresh to retry.").help(error)
                }
            }
            .font(.caption)
            .task {
                if session.equalizer == nil { await session.loadSetting(.equalizer(nil)) }
            }
        }
        if session.offersGestures {
            Divider()
            DisclosureGroup(isExpanded: $expanded) {
                if let items = session.gestures {
                    if items.isEmpty {
                        Text("No assignments reported.")
                    } else {
                        GestureTable(items: items)
                    }
                } else if let error = session.gestureError {
                    Text("Controls unavailable. Refresh to retry.").help(error)
                } else {
                    Text("Reading touch controls…").foregroundStyle(.secondary)
                }
            } label: {
                HStack {
                    Text("Touch Controls").fontWeight(.medium)
                    Spacer()
                    if expanded { refresh(.gestures, label: "Refresh touch controls") }
                }
            }
            .font(.caption)
            .disabled(!expanded && session.loadingSetting != nil)
            .onChange(of: expanded) { _, open in
                if open { Task { await session.loadSetting(.gestures) } }
            }
        }
    }

    @ViewBuilder
    private func refresh(_ setting: DeviceSession.Setting, label: String) -> some View {
        let changingEqualizer = session.pendingPreset != nil || session.pendingCurve != nil
        if session.loadingSetting == setting || (setting == .equalizer(nil) && changingEqualizer) {
            ProgressView().controlSize(.mini).frame(width: 18, height: 16)
        } else {
            Button {
                Task { await session.loadSetting(setting) }
            } label: {
                Image(systemName: "arrow.clockwise").frame(width: 18, height: 16)
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .disabled(session.loadingSetting != nil)
            .accessibilityLabel(label)
            .help(label)
        }
    }
}

struct GestureTable: View {
    let items: [Gesture]

    struct Row: Equatable {
        let context: String
        let title: String
        var left: String?
        var right: String?
    }

    // Pair by protocol codes so unknown gestures never merge just because their labels match.
    static func rows(_ items: [Gesture]) -> [Row] {
        let grouped = Dictionary(grouping: items) { Array($0.codes.dropFirst().prefix(2)) }
        return grouped.keys.sorted { $0.lexicographicallyPrecedes($1) }.compactMap { key in
            guard key.count == 2, let pair = grouped[key], let first = pair.first else { return nil }
            let context = switch first.context {
            case "not in a call": "Media"
            case "in a call": "Calls"
            default: "Context \(key[0])"
            }
            let title = switch first.gesture {
            case "single tap": "Single tap"
            case "double tap": "Double tap"
            case "triple tap": "Triple tap"
            case "press and hold": "Hold"
            case "touch and hold longer": "Long hold"
            default: "Gesture \(key[1])"
            }
            var row = Row(context: context, title: title)
            for item in pair {
                let action = switch item.action {
                case "none": "Unassigned"
                case "noise cancelling / transparency": "Noise control"
                case "next song": "Next track"
                case "previous song": "Previous track"
                case "answer/end call": "Answer / end"
                case "reject/end call": "Reject / end"
                default: item.action ?? "Unknown"
                }
                if item.side == "left" { row.left = action }
                if item.side == "right" { row.right = action }
            }
            return row
        }
    }

    private func assignment(_ action: String?) -> some View {
        Text(action ?? "–")
            .foregroundStyle(action == nil || action == "Unassigned" ? Color.secondary : Color.primary)
    }

    var body: some View {
        let rows = Self.rows(items)
        Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 7) {
            ForEach(rows.indices, id: \.self) { index in
                let row = rows[index]
                if index == 0 || rows[index - 1].context != row.context {
                    GridRow {
                        Text(row.context)
                        Text("Left").frame(maxWidth: .infinity, alignment: .leading)
                        Text("Right").frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .foregroundStyle(.secondary)
                    .fontWeight(.semibold)
                    .padding(.top, 5)
                }
                GridRow {
                    Text(row.title).foregroundStyle(.secondary)
                    assignment(row.left)
                    assignment(row.right)
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("\(row.context), \(row.title), left: \(row.left ?? "unknown"), right: \(row.right ?? "unknown")")
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(.vertical, 5)
    }
}
