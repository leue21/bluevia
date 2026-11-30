import SwiftUI

@main
struct BlueBudApp: App {
    @StateObject private var model = AppModel()

    var body: some Scene {
        MenuBarExtra {
            ContentView(model: model)
        } label: {
            if let title = model.batteryTitle {
                Label {
                    Text(title)
                } icon: {
                    Image(nsImage: MenuBarIcon.image)
                }
                .labelStyle(.titleAndIcon)
            } else {
                Image(nsImage: MenuBarIcon.image)
            }
        }
        .menuBarExtraStyle(.window)
    }
}
