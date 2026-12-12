import AppKit
import SwiftUI

struct DeviceNotification: Equatable {
    enum Reason { case connected, noiseChanged, lowBattery }

    let deviceID: String
    let name: String
    let subtitle: String
    let symbol: String
    let batteryPercent: Int?
    let reason: Reason
}

struct DeviceNotificationView: View {
    let notification: DeviceNotification

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: notification.symbol)
                .font(.system(size: 29, weight: .medium))
                .frame(width: 40)
                .accessibilityHidden(true)
            VStack(spacing: 3) {
                Text(notification.name)
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(.primary)
                Text(notification.subtitle)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(.secondary)
            }
            .lineLimit(1)
            .frame(maxWidth: .infinity)
            ZStack {
                Circle().stroke(.primary.opacity(0.12), lineWidth: 4)
                if let percent = notification.batteryPercent {
                    Circle()
                        .trim(from: 0, to: CGFloat(percent) / 100)
                        .stroke(percent <= 20 ? Color.orange : Color.green,
                                style: StrokeStyle(lineWidth: 4, lineCap: .round))
                        .rotationEffect(.degrees(-90))
                    Text("\(percent)")
                        .font(.system(size: 13, weight: .semibold, design: .rounded))
                        .monospacedDigit()
                } else {
                    Text("–").foregroundStyle(.secondary)
                }
            }
            .frame(width: 44, height: 44)
            .accessibilityLabel(notification.batteryPercent.map { "Battery \($0) percent" }
                                ?? "Battery unknown")
        }
        .padding(.horizontal, 16)
        .frame(width: 320, height: 72)
        .background(.regularMaterial, in: Capsule())
        .overlay(Capsule().stroke(.primary.opacity(0.15), lineWidth: 1))
        .padding(1)
    }
}

/// One transient panel: it never activates the app or intercepts pointer input.
@MainActor
final class DeviceNotificationPresenter {
    private var panel: NSPanel?
    private var current: DeviceNotification?
    private var dismissal: Task<Void, Never>?

    func show(_ notification: DeviceNotification) {
        dismissal?.cancel()
        let panel = panel ?? makePanel()
        self.panel = panel
        current = notification
        panel.contentView = NSHostingView(rootView: DeviceNotificationView(notification: notification))
        let screen = NSScreen.screens.first { $0.frame.contains(NSEvent.mouseLocation) }
            ?? NSScreen.main
        guard let screen else { return }
        let frame = screen.visibleFrame
        panel.setFrame(NSRect(x: frame.maxX - 322 - 16, y: frame.maxY - 74 - 10,
                              width: 322, height: 74), display: true)
        panel.orderFrontRegardless()
        dismissal = Task { [weak self] in
            do { try await Task.sleep(nanoseconds: 3_000_000_000) }
            catch { return }
            self?.panel?.orderOut(nil)
            self?.current = nil
        }
    }

    /// Fill in a late battery/noise reply without extending the notification's lifetime.
    func refresh(_ notification: DeviceNotification) {
        guard let current, current.reason != .lowBattery, current.deviceID == notification.deviceID,
              let panel, panel.isVisible else { return }
        let updated = DeviceNotification(
            deviceID: notification.deviceID, name: notification.name,
            subtitle: notification.subtitle, symbol: notification.symbol,
            batteryPercent: notification.batteryPercent, reason: current.reason)
        self.current = updated
        panel.contentView = NSHostingView(rootView: DeviceNotificationView(notification: updated))
    }

    private func makePanel() -> NSPanel {
        let panel = NSPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel],
                            backing: .buffered, defer: false)
        panel.isReleasedWhenClosed = false
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.level = .statusBar
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        panel.hidesOnDeactivate = false
        panel.ignoresMouseEvents = true
        return panel
    }
}
