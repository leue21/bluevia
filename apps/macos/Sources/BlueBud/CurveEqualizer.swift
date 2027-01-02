import SwiftUI
// Not the whole module: its State clashes with SwiftUI's.
import struct BlueviaFFI.DeviceEntry
import struct BlueviaFFI.Equalizer
import struct BlueviaFFI.EqualizerCurve

/// The user's own equalizer curve for each device. Headphones hold a single curve, so a
/// preset replaces it there; this copy brings it back.
struct SavedCurves {
    private static let key = "equalizerCurves.v1"
    let defaults: UserDefaults

    private var all: [String: [Int]] {
        defaults.dictionary(forKey: Self.key) as? [String: [Int]] ?? [:]
    }

    /// Nil when there is none that fits the device.
    func curve(for entry: DeviceEntry, like current: EqualizerCurve) -> [Int16]? {
        guard let saved = all[entry.key]?.compactMap(Int16.init(exactly:)),
              saved.count == current.gains.count,
              saved.allSatisfy({ abs(Int($0)) <= Int(current.limit) }) else { return nil }
        return saved
    }

    func save(_ gains: [Int16], for entry: DeviceEntry) {
        var all = all
        all[entry.key] = gains.map(Int.init)
        defaults.set(all, forKey: Self.key)
    }
}

/// A preset menu and a slider for each band, for headphones that take the user's own curve.
struct CurveEqualizer: View {
    @ObservedObject var session: DeviceSession
    let equalizer: Equalizer
    let curve: EqualizerCurve
    @State private var adjusting: Bool
    /// The gains while a slider moves.
    @State private var draft: [Int16]?

    init(session: DeviceSession, equalizer: Equalizer, curve: EqualizerCurve, adjusting: Bool = false) {
        self.session = session
        self.equalizer = equalizer
        self.curve = curve
        _adjusting = State(initialValue: adjusting)
    }

    private enum Choice: Hashable {
        case custom
        case preset(UInt8)
    }

    private var gains: [Int16] { draft ?? session.pendingCurve ?? curve.gains }

    private var choice: Choice {
        if draft != nil || session.pendingCurve != nil { return .custom }
        return (session.pendingPreset ?? equalizer.current).map(Choice.preset) ?? .custom
    }

    var body: some View {
        HStack {
            Picker("Preset", selection: Binding(get: { choice }, set: select)) {
                Text("Custom").tag(Choice.custom)
                Divider()
                ForEach(Array(equalizer.presets.enumerated()), id: \.offset) { index, name in
                    Text(name).tag(Choice.preset(UInt8(index)))
                }
            }
            .labelsHidden()
            .controlSize(.small)
            .disabled(session.loadingSetting != nil || session.pendingCurve != nil)
            .accessibilityLabel("Equalizer preset")
            .fixedSize()
            Spacer()
            Button {
                adjusting.toggle()
            } label: {
                Image(systemName: "slider.vertical.3").frame(width: 22, height: 18)
            }
            .buttonStyle(.plain)
            .foregroundStyle(adjusting ? Color.accentColor : Color.secondary)
            .help(adjusting ? "Hide the bands" : "Adjust the bands")
            .accessibilityLabel(adjusting ? "Hide the bands" : "Adjust the bands")
        }
        if adjusting {
            HStack(spacing: 0) {
                ForEach(gains.indices, id: \.self) { band in
                    BandSlider(frequency: curve.frequencies[band], gain: gains[band], limit: curve.limit) { gain in
                        var new = gains
                        new[band] = gain
                        draft = new
                    } commit: { gain in
                        var new = gains
                        new[band] = gain
                        draft = nil
                        Task { await session.setCurve(new) }
                    }
                }
            }
        }
    }

    private func select(_ choice: Choice) {
        switch choice {
        case .custom:
            let saved = session.savedCurves?.curve(for: session.entry, like: curve)
            Task { await session.setCurve(saved ?? curve.gains) }
        case .preset(let index):
            Task { await session.loadSetting(.equalizer(.preset(index: index))) }
        }
    }
}

/// One band: drag to change it, double-click for 0 dB.
struct BandSlider: View {
    let frequency: UInt16
    let gain: Int16
    let limit: Int16
    let change: (Int16) -> Void
    let commit: (Int16) -> Void

    private static let height: CGFloat = 84
    private static let knob: CGFloat = 12
    /// Half a dB.
    static let step: Int16 = 5

    /// The gain at a height within the slider, from the top, in whole steps.
    static func gain(at y: CGFloat, limit: Int16) -> Int16 {
        let travel = height - knob
        let share = 1 - 2 * (y - knob / 2) / travel
        let steps = (min(max(share, -1), 1) * CGFloat(limit) / CGFloat(step)).rounded()
        return Int16(steps) * step
    }

    static func label(hertz: UInt16) -> String {
        hertz < 1000 ? "\(hertz)" : "\((Double(hertz) / 1000).formatted(.number.precision(.fractionLength(0...1))))k"
    }

    private var decibels: String {
        (Double(gain) / 10).formatted(.number.precision(.fractionLength(0...1)).sign(strategy: .always(includingZero: false)))
    }

    var body: some View {
        // A curve made elsewhere may go past the limit.
        let share = CGFloat(min(max(gain, -limit), limit)) / CGFloat(limit)
        let offset = -share * (Self.height - Self.knob) / 2
        VStack(spacing: 3) {
            Text(decibels).monospacedDigit().foregroundStyle(.secondary)
            ZStack {
                Capsule().fill(Color.primary.opacity(0.15)).frame(width: 4)
                Capsule().fill(Color.accentColor).frame(width: 4, height: abs(offset)).offset(y: offset / 2)
                Circle().fill(Color.white).shadow(radius: 1).frame(width: Self.knob, height: Self.knob)
                    .offset(y: offset)
            }
            .frame(maxWidth: .infinity)
            .frame(height: Self.height)
            .contentShape(Rectangle())
            .gesture(DragGesture(minimumDistance: 2)
                .onChanged { change(Self.gain(at: $0.location.y, limit: limit)) }
                .onEnded { commit(Self.gain(at: $0.location.y, limit: limit)) })
            .simultaneousGesture(TapGesture(count: 2).onEnded { commit(0) })
            Text(Self.label(hertz: frequency)).foregroundStyle(.secondary)
        }
        .font(.system(size: 9))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(Self.label(hertz: frequency)) hertz")
        .accessibilityValue("\(decibels) decibels")
        .accessibilityAdjustableAction { direction in
            let change = direction == .increment ? 2 * Self.step : -2 * Self.step
            commit(min(max(gain + change, -limit), limit))
        }
    }
}
