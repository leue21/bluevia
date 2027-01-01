import AppKit

@MainActor
enum MenuBarIcon {
    private static let symbol = NSImage(systemSymbolName: "earbuds", accessibilityDescription: "BlueBud")!
        .withSymbolConfiguration(.init(pointSize: 14, weight: .regular))!
    private static let chargingSymbol = NSImage(systemSymbolName: "battery.100.bolt", accessibilityDescription: "Charging")!
        .withSymbolConfiguration(.init(pointSize: 12, weight: .medium))!
    private static let font = NSFont.monospacedDigitSystemFont(ofSize: 12, weight: .regular)

    private static var latest: (status: MenuStatus, image: NSImage)?

    /// The icon for `status`, drawn again only when that changed.
    static func image(for status: MenuStatus) -> NSImage {
        if let latest, latest.status == status { return latest.image }
        let image = image(connected: status.connected, battery: status.battery.map { "\($0.percent)%" },
                          charging: status.battery?.charging == true)
        latest = (status, image)
        return image
    }

    /// A single template preserves digit spacing and opacity in the native status item.
    /// Keep the symbol on the right so hiding the percentage doesn't move it.
    static func image(connected: Bool, battery: String?, charging: Bool = false) -> NSImage {
        let glyph = charging ? chargingSymbol : symbol
        let attributes: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: NSColor.black]
        let percentage = battery.map { NSAttributedString(string: $0, attributes: attributes) }
        let width = percentage == nil ? 0 : ceil(("100%" as NSString).size(withAttributes: attributes).width) + 4
        let size = NSSize(width: width + max(symbol.size.width, chargingSymbol.size.width), height: 18)
        let image = NSImage(size: size, flipped: false) { rect in
            let bounds = NSRect(x: width + (rect.width - width - glyph.size.width) / 2,
                                y: (rect.height - glyph.size.height) / 2,
                                width: glyph.size.width, height: glyph.size.height)
            glyph.draw(in: bounds, from: .zero, operation: .sourceOver, fraction: connected ? 1 : 0.55)
            if let percentage {
                percentage.draw(at: NSPoint(x: width - 4 - ceil(percentage.size().width),
                                             y: (rect.height - percentage.size().height) / 2))
            }
            return true
        }
        image.isTemplate = true
        image.accessibilityDescription = battery.map { "BlueBud, \($0)" } ?? "BlueBud"
        if charging { image.accessibilityDescription = "BlueBud, \(battery ?? ""), charging" }
        return image
    }
}
