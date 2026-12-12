import AppKit
import SwiftUI
import UniformTypeIdentifiers

enum Contribution {
    static let supportURL = URL(string: "https://github.com/leue21/bluevia/issues/new?template=device-support.yml")!
    static let reportURL = URL(string: "https://github.com/leue21/bluevia/issues/new?template=compatibility.yml")!
    static let matrixURL = URL(string: "https://github.com/leue21/bluevia/blob/main/docs/compatibility.md")!

    enum Feature: String, CaseIterable {
        case battery, charging, noiseCancellation = "noise_cancellation", transparency, volume
        case sharedAudio = "shared_audio"

        var title: String { rawValue.replacingOccurrences(of: "_", with: " ").capitalized }
    }

    enum Result: String, CaseIterable {
        case untested = "not_tested", works, failed = "does_not_work"
        var label: String {
            switch self {
            case .untested: "Not tested"
            case .works: "Works"
            case .failed: "Doesn’t work"
            }
        }
    }

    static func catalogSummary(_ snapshot: String) -> String {
        guard let report = try? JSONSerialization.jsonObject(with: Data(snapshot.utf8)) as? [String: Any],
              let devices = report["devices"] as? [[String: Any]],
              let tests = devices.first?["catalog_tests"] as? [[String: Any]],
              !tests.isEmpty else { return "No matching compatibility report" }
        return tests.compactMap { test -> String? in
            guard let status = test["status"] as? String else { return nil }
            let firmware = test["firmware"] as? String ?? "unknown"
            return status.replacingOccurrences(of: "-", with: " ").capitalized + " · firmware " + firmware
        }.joined(separator: "\n")
    }

    // The display name is deliberately unavailable to the serializer.
    static func data(snapshot: String, answers: [Feature: Result]) throws -> Data {
        guard var report = try JSONSerialization.jsonObject(with: Data(snapshot.utf8)) as? [String: Any] else {
            throw CocoaError(.fileReadCorruptFile)
        }
        report["observations"] = Dictionary(uniqueKeysWithValues: Feature.allCases.map {
            ($0.rawValue, (answers[$0] ?? .untested).rawValue)
        })
        return try JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
    }

    @MainActor
    static func show(snapshot: String, localName: String) {
        let content = CompatibilityView(snapshot: snapshot, localName: localName)
        let window = NSWindow(contentViewController: NSHostingController(rootView: content))
        window.styleMask = [.titled, .closable, .miniaturizable]
        window.title = "BlueBud Compatibility Report"
        window.center()
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
    }
}

private struct CompatibilityView: View {
    let snapshot: String
    let localName: String
    @State private var answers: [Contribution.Feature: Contribution.Result] = [:]
    @State private var reviewing = false
    @State private var preview = Data()
    @State private var message: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(reviewing ? "Review your report" : "What did you test?").font(.title2.bold())
            if reviewing {
                Text("Export this JSON or copy it into the GitHub form. Enter the public model and firmware there. Opening the form sends no report data.")
                ScrollView {
                    Text(String(decoding: preview, as: UTF8.self))
                        .font(.system(.caption, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(10)
                }
                .frame(height: 310)
                .background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
            } else {
                Text(localName).font(.headline).lineLimit(1)
                Text(Contribution.catalogSummary(snapshot)).font(.caption).foregroundStyle(.secondary)
                Text("Only mark features you tried. The report omits custom device names and identifiers. Nothing is uploaded automatically.")
                ForEach(Contribution.Feature.allCases, id: \.self) { feature in
                    HStack {
                        Text(feature.title).frame(width: 130, alignment: .leading)
                        Picker(feature.title, selection: Binding(
                            get: { answers[feature] ?? .untested },
                            set: { answers[feature] = $0 }
                        )) {
                            ForEach(Contribution.Result.allCases, id: \.self) { choice in
                                Text(choice.label).tag(choice)
                            }
                        }
                        .labelsHidden()
                        .pickerStyle(.segmented)
                    }
                }
            }
            if let message { Text(message).font(.caption).foregroundStyle(.secondary) }
            Divider()
            HStack {
                if reviewing {
                    Button("Back") { reviewing = false; message = nil }
                    Spacer()
                    Button("Export JSON…", action: save)
                    Link("Open GitHub Form", destination: Contribution.reportURL)
                } else {
                    Link("Request Device Support", destination: Contribution.supportURL)
                    Spacer()
                    Button("Preview Report") {
                        do {
                            preview = try Contribution.data(snapshot: snapshot, answers: answers)
                            reviewing = true
                        } catch { message = error.localizedDescription }
                    }
                    .keyboardShortcut(.defaultAction)
                }
            }
        }
        .padding(22)
        .frame(width: 510)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func save() {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.json]
        panel.nameFieldStringValue = "bluevia-report.json"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            try preview.write(to: url, options: .atomic)
            message = "Report saved locally."
        } catch { message = error.localizedDescription }
    }
}
