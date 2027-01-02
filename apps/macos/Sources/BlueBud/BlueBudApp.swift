import AppIntents
import SwiftUI

@main
struct BlueBudApp: App {
    @StateObject private var model: AppModel

    init() {
        let model = AppModel()
        _model = StateObject(wrappedValue: model)
        // Shortcuts act on the same model; macOS starts BlueBud for them when it is not running.
        AppDependencyManager.shared.add(dependency: model)
    }

    var body: some Scene {
        MenuBarExtra {
            ContentView(model: model, audio: model.audio)
        } label: {
            Image(nsImage: MenuBarIcon.image(for: model.menu))
        }
        .menuBarExtraStyle(.window)
    }
}
