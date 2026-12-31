import PhotosUI
import SwiftUI

/// The iOS shell of `A-032`: it picks photographs, hands them to the application through the bridge, and shows what comes back.
@main
struct PhotoToSolidApp: App {
    var body: some Scene {
        WindowGroup { JobView() }
    }
}

struct JobView: View {
    @State private var picked: [PhotosPickerItem] = []
    @State private var mode = "parametric"
    @State private var route = ""
    @State private var format = "3mf"
    @State private var depth = 0.0
    @State private var marker = 0.0
    @State private var level = false
    @State private var shown = ""
    @State private var written: URL?
    @State private var application: Application?

    var body: some View {
        Form {
            PhotosPicker("Photographs", selection: $picked, matching: .images)
            Picker("Make", selection: $mode) {
                Text("a parametric part").tag("parametric")
                Text("an organic solid").tag("organic")
                Text("a hybrid").tag("hybrid")
            }
            Picker("Route", selection: $route) {
                Text("chosen from the photographs").tag("")
                Text("measured from many photographs").tag("measured")
                Text("from a few photographs").tag("sparse-view")
                Text("from one photograph").tag("single-image")
                Text("a relief, from one viewpoint under several lights").tag("relief")
            }
            TextField("Depth in millimetres", value: $depth, format: .number).keyboardType(.decimalPad)
            TextField("Side of the printed marker in millimetres", value: $marker, format: .number).keyboardType(.decimalPad)
            Toggle("The marker lies level with the face of the part that the photo shows", isOn: $level)
            Picker("Format", selection: $format) {
                Text("3MF").tag("3mf")
                Text("STL").tag("stl")
                Text("STEP").tag("step")
            }
            Button("Make") { Task { await make() } }.disabled(picked.isEmpty)
            Text(shown)
            if let written { ShareLink("Save the file", item: written) }
        }
    }

    /// The choices as the application reads them.
    private func choices() throws -> String {
        let chosen: [String: Any] = ["mode": mode, "route": route.isEmpty ? NSNull() : route, "format": format, "depth": depth, "markerSide": marker, "markerLevel": level]
        return String(decoding: try JSONSerialization.data(withJSONObject: chosen), as: UTF8.self)
    }

    @MainActor
    private func make() async {
        written = nil
        shown = "Working."
        do {
            let application = try opened()
            for (number, item) in picked.enumerated() {
                guard let data = try await item.loadTransferable(type: Data.self) else { continue }
                let file = RustVec<UInt8>()
                for byte in data { file.push(value: byte) }
                application.add_photo("photograph-\(number)", file)
            }
            let status = try application.submit(choices()).toString()
            shown = status
            if status == "completed" {
                let target = URL.documentsDirectory.appending(path: "solid.\(format)")
                _ = try application.export_to(target.path)
                written = target
            }
        } catch let error as RustString {
            shown = error.toString()
        } catch {
            shown = error.localizedDescription
        }
    }

    private func opened() throws -> Application {
        if let application { return application }
        let made = try Application.open(URL.applicationSupportDirectory.path, Bundle.main.privateFrameworksPath ?? "")
        application = made
        return made
    }
}
