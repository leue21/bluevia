import SwiftUI

@main
struct BlueBudApp: App {
    @StateObject private var model = AppModel()

    var body: some Scene {
        MenuBarExtra {
            ContentView(model: model, audio: model.audio)
        } label: {
            Image(nsImage: MenuBarIcon.image(for: model.menu))
        }
        .menuBarExtraStyle(.window)
    }
}
