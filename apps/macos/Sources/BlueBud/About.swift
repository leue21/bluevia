import AppKit

/// The About panel and the manual update check. BlueBud makes no network request until
/// the user chooses Check for Updates.
enum About {
    static let repositoryURL = URL(string: "https://github.com/leue21/bluevia")!
    static let releasesURL = URL(string: "https://github.com/leue21/bluevia/releases")!
    static let latestReleaseAPI = URL(string: "https://api.github.com/repos/leue21/bluevia/releases/latest")!
    static let upgradeCommand = "brew upgrade --cask leue21/tap/bluebud"

    /// The bundle's short version, or nil when run outside BlueBud.app (`swift run`).
    static var version: String? {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
    }

    @MainActor
    static func show() {
        let credits = NSMutableAttributedString(
            string: "Battery and noise controls for Bluetooth headphones.\n\n",
            attributes: [.font: NSFont.systemFont(ofSize: NSFont.smallSystemFontSize)]
        )
        credits.append(NSAttributedString(
            string: "github.com/leue21/bluevia",
            attributes: [.link: repositoryURL, .font: NSFont.systemFont(ofSize: NSFont.smallSystemFontSize)]
        ))
        credits.append(NSAttributedString(
            string: "\nMIT License",
            attributes: [.font: NSFont.systemFont(ofSize: NSFont.smallSystemFontSize),
                         .foregroundColor: NSColor.secondaryLabelColor]
        ))
        let paragraph = NSMutableParagraphStyle()
        paragraph.alignment = .center
        credits.addAttribute(.paragraphStyle, value: paragraph, range: NSRange(location: 0, length: credits.length))

        var options: [NSApplication.AboutPanelOptionKey: Any] = [
            .applicationName: "BlueBud",
            .credits: credits,
        ]
        if version == nil { options[.applicationVersion] = "development build" }
        NSApp.activate()
        NSApp.orderFrontStandardAboutPanel(options: options)
    }
}

/// The latest published release, as GitHub's releases API reports it.
struct Release: Decodable, Equatable {
    let tagName: String
    let htmlURL: URL

    enum CodingKeys: String, CodingKey {
        case tagName = "tag_name"
        case htmlURL = "html_url"
    }

    var version: String { tagName.hasPrefix("v") ? String(tagName.dropFirst()) : tagName }
}

enum UpdateCheck {
    enum Outcome: Equatable {
        case upToDate(current: String)
        case available(current: String, release: Release)
    }

    /// Compares dotted numeric versions ("0.10.0" > "0.9.2"); missing components count as 0.
    /// Anything after a "-" (a prerelease suffix) is ignored.
    static func isNewer(_ candidate: String, than current: String) -> Bool {
        func parts(_ version: String) -> [Int] {
            let core = version.split(separator: "-", maxSplits: 1).first.map(String.init) ?? version
            return core.split(separator: ".").map { Int($0) ?? 0 }
        }
        let lhs = parts(candidate), rhs = parts(current)
        for index in 0..<max(lhs.count, rhs.count) {
            let left = index < lhs.count ? lhs[index] : 0
            let right = index < rhs.count ? rhs[index] : 0
            if left != right { return left > right }
        }
        return false
    }

    static func outcome(current: String, latest: Release) -> Outcome {
        isNewer(latest.version, than: current)
            ? .available(current: current, release: latest)
            : .upToDate(current: current)
    }

    static func fetchLatest(session: URLSession = .shared) async throws -> Release {
        var request = URLRequest(url: About.latestReleaseAPI, timeoutInterval: 15)
        request.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        request.setValue("BlueBud/\(About.version ?? "dev")", forHTTPHeaderField: "User-Agent")
        let (data, response) = try await session.data(for: request)
        guard let http = response as? HTTPURLResponse, http.statusCode == 200 else {
            throw URLError(.badServerResponse)
        }
        return try JSONDecoder().decode(Release.self, from: data)
    }

    @MainActor
    static func run() async {
        let alert = NSAlert()
        guard let current = About.version else {
            alert.messageText = "Updates are unavailable for development builds"
            alert.informativeText = "Build BlueBud from the latest source, or install it with Homebrew."
            present(alert)
            return
        }
        do {
            switch outcome(current: current, latest: try await fetchLatest()) {
            case .upToDate(let current):
                alert.messageText = "BlueBud is up to date"
                alert.informativeText = "Version \(current) is the latest release."
                present(alert)
            case .available(let current, let release):
                alert.messageText = "BlueBud \(release.version) is available"
                alert.informativeText = """
                    You have version \(current). If you installed BlueBud with Homebrew, run:

                    \(About.upgradeCommand)
                    """
                alert.addButton(withTitle: "View Release")
                alert.addButton(withTitle: "Copy Command")
                alert.addButton(withTitle: "Later")
                switch present(alert) {
                case .alertFirstButtonReturn:
                    NSWorkspace.shared.open(release.htmlURL)
                case .alertSecondButtonReturn:
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(About.upgradeCommand, forType: .string)
                default:
                    break
                }
            }
        } catch {
            alert.alertStyle = .warning
            alert.messageText = "Couldn’t check for updates"
            alert.informativeText = error.localizedDescription
            alert.addButton(withTitle: "OK")
            alert.addButton(withTitle: "Open Releases Page")
            if present(alert) == .alertSecondButtonReturn {
                NSWorkspace.shared.open(About.releasesURL)
            }
        }
    }

    @MainActor @discardableResult
    private static func present(_ alert: NSAlert) -> NSApplication.ModalResponse {
        NSApp.activate()
        return alert.runModal()
    }
}
