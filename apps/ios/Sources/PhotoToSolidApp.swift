import PhotosUI
import SwiftUI

/// The iOS shell of `A-032`: it picks photographs, hands them to the application through the bridge, and shows what comes back.
@main
struct PhotoToSolidApp: App {
    var body: some Scene {
        WindowGroup { JobView() }
    }
}

/// How a job stands, as the application gives it.
private struct Status: Decodable {
    var state: String
    var diagnostic: String?
    var said: [String]
    var ways: [Way]
}

/// A thing that the user can do about a job that has stopped.
private struct Way: Decodable, Identifiable {
    var action: String
    var words: String
    var id: String { action }
}

/// A tap on a photograph that says whether the object is there.
private struct Mark: Identifiable {
    let id = UUID()
    var photo: Int
    var place: CGPoint
    var foreground: Bool
}

/// The limits of the printer that the user can set, by the names that the application reads.
private let limitNames = [("wallMin", "Thinnest wall in millimetres"), ("overhangMax", "Steepest overhang in degrees from vertical"), ("bodiesMax", "Most separate bodies"), ("toppleMin", "Smallest angle at which it may topple, in degrees")]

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
    @State private var ways: [Way] = []
    @State private var made = "3mf"
    @State private var copies: [URL] = []
    @State private var marks: [Mark] = []
    @State private var foreground = true
    @State private var limits: [String: String] = [:]
    @State private var application: Application?

    var body: some View {
        Form {
            PhotosPicker("Photographs", selection: $picked, matching: .images)
            if !copies.isEmpty {
                Picker("Mark", selection: $foreground) {
                    Text("the object").tag(true)
                    Text("the background").tag(false)
                }.pickerStyle(.segmented)
                ForEach(Array(copies.enumerated()), id: \.element) { number, copy in photograph(number, copy) }
                Button("Remove the marks") { marks = [] }
            }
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
            DisclosureGroup("Limits of your printer") {
                ForEach(limitNames, id: \.0) { name, label in
                    TextField(label, text: Binding(get: { limits[name] ?? "" }, set: { limits[name] = $0 })).keyboardType(.decimalPad)
                }
            }
            Button("Make") { made = format; run { try $0.submit(choices()).toString() } }.disabled(copies.isEmpty)
            Text(shown).accessibilityIdentifier("status")
            ForEach(ways) { way in
                Button(way.words) {
                    if way.action == "export-stl" { made = "stl" }
                    run { try $0.take(way.action).toString() }
                }
            }
            if let written { ShareLink("Save the file", item: written) }
        }.onChange(of: picked) { Task { await take() } }
    }

    /// The choices as the application reads them.
    private func choices() throws -> String {
        let placed = marks.map { ["photo": $0.photo, "place": [$0.place.x, $0.place.y], "foreground": $0.foreground] as [String: Any] }
        let printer = limits.compactMapValues { text in Double(text) }
        let chosen: [String: Any] = ["mode": mode, "route": route.isEmpty ? NSNull() : route, "format": format, "depth": depth, "markerSide": marker, "markerLevel": level, "marks": placed, "printer": printer]
        return String(decoding: try JSONSerialization.data(withJSONObject: chosen), as: UTF8.self)
    }

    /// Lets the application work, and shows how the job then stands and what the user can do about it.
    private func run(_ work: (Application) throws -> String) {
        written = nil
        ways = []
        shown = "Working."
        do {
            let application = try opened()
            let status = try JSONDecoder().decode(Status.self, from: Data(work(application).utf8))
            shown = ([status.state, status.diagnostic].compactMap { $0 } + status.said).joined(separator: "\n")
            ways = status.ways
            if status.state == "completed" {
                let target = URL.documentsDirectory.appending(path: "solid.\(made)")
                _ = try application.export_to(target.path)
                written = target
            }
        } catch let error as RustString {
            shown = error.toString()
        } catch {
            shown = error.localizedDescription
        }
    }

    /// Hands the photographs to the application, and shows the copies that it makes of them.
    @MainActor
    private func take() async {
        marks = []
        copies = []
        do {
            let application = try opened()
            application.clear()
            var made: [URL] = []
            for item in picked {
                guard let data = try await item.loadTransferable(type: Data.self) else { continue }
                let file = RustVec<UInt8>()
                for byte in data { file.push(value: byte) }
                application.add_photo("photograph-\(made.count)", file)
                // A new name for each, since the view keeps what it has read under an address.
                let copy = URL.cachesDirectory.appending(path: "\(UUID().uuidString).bmp")
                _ = try application.preview(UInt(made.count), copy.path)
                made.append(copy)
            }
            copies = made
        } catch let error as RustString {
            shown = error.toString()
        } catch {
            shown = error.localizedDescription
        }
    }

    /// A photograph on which a tap marks the object or the background.
    private func photograph(_ number: Int, _ copy: URL) -> some View {
        AsyncImage(url: copy) { image in
            image.resizable().scaledToFit().overlay {
                GeometryReader { area in
                    Color.clear.contentShape(Rectangle()).onTapGesture { place in
                        marks.append(Mark(photo: number, place: CGPoint(x: place.x / area.size.width, y: place.y / area.size.height), foreground: foreground))
                    }
                    ForEach(marks.filter { $0.photo == number }) { mark in
                        Circle().fill(mark.foreground ? .green : .red).frame(width: 12, height: 12)
                            .position(x: mark.place.x * area.size.width, y: mark.place.y * area.size.height)
                    }
                }
            }
        } placeholder: { ProgressView() }
        .accessibilityLabel("Photograph \(number + 1)")
    }

    private func opened() throws -> Application {
        if let application { return application }
        let made = try Application.open(URL.applicationSupportDirectory.path, Bundle.main.privateFrameworksPath ?? "")
        application = made
        return made
    }
}
