import SwiftUI

@main
struct BlueBudApp: App {
    @StateObject private var model = AppModel()

    var body: some Scene {
        MenuBarExtra {
            ContentView(model: model)
        } label: {
            Image(nsImage: MenuBarIcon.image(
                connected: model.groups.contains(where: \.connected),
                battery: model.batteryTitle
            ))
        }
        .menuBarExtraStyle(.window)
    }
}
