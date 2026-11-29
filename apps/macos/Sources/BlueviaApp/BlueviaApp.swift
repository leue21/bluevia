import SwiftUI

@main
struct BlueviaMenuBarApp: App {
    @StateObject private var model = AppModel()

    var body: some Scene {
        MenuBarExtra {
            ContentView(model: model)
        } label: {
            if let title = model.batteryTitle {
                Label(title, systemImage: "headphones")
                    .labelStyle(.titleAndIcon)
            } else {
                Image(systemName: "headphones")
            }
        }
        .menuBarExtraStyle(.window)
    }
}
