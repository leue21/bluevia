import AppKit
import SwiftUI

/// `MenuBarExtra` windows grow with their content but never shrink. This sizes the
/// hosting window to the content's height, keeping its top edge under the menu bar.
struct FitWindowHeight: ViewModifier {
    @State private var height: CGFloat = 0

    func body(content: Content) -> some View {
        content
            .background(
                GeometryReader { proxy in
                    Color.clear.preference(key: ContentHeight.self, value: proxy.size.height)
                }
            )
            .onPreferenceChange(ContentHeight.self) { height = $0 }
            .background(WindowResizer(height: height))
    }
}

private struct ContentHeight: PreferenceKey {
    static let defaultValue: CGFloat = 0
    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) {
        value = max(value, nextValue())
    }
}

private struct WindowResizer: NSViewRepresentable {
    let height: CGFloat

    func makeNSView(context: Context) -> NSView { NSView() }

    func updateNSView(_ view: NSView, context: Context) {
        let height = height
        DispatchQueue.main.async {
            guard height > 0, let window = view.window else { return }
            let target = window.frameRect(
                forContentRect: NSRect(x: 0, y: 0, width: window.frame.width, height: height)
            ).height
            guard abs(window.frame.height - target) > 0.5 else { return }
            var frame = window.frame
            frame.origin.y += frame.height - target
            frame.size.height = target
            window.setFrame(frame, display: true)
        }
    }
}

extension View {
    func fitWindowHeight() -> some View {
        modifier(FitWindowHeight())
    }
}
