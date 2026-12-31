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
    var measurable: Bool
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
    var kind: Kind
}

/// What a tap on a photograph marks.
private enum Kind: String, CaseIterable {
    case object = "the object"
    case background = "the background"
    case region = "a region's corner"

    var colour: Color { self == .object ? .green : self == .background ? .red : .blue }
}

/// A component of the application with its licence texts.
private struct Component: Decodable, Identifiable {
    var name: String
    var licence: String?
    var texts: [String: String]
    var id: String { name }
}

/// Lists every component of the application with its licence, whose texts open from its name (A-044).
private struct LicencesView: View {
    @State private var components: [Component] = []
    @State private var failed = ""

    var body: some View {
        NavigationStack {
            List {
                if !failed.isEmpty { Text(failed) }
                ForEach(components) { component in
                    NavigationLink([component.name, component.licence].compactMap { $0 }.joined(separator: ": ")) {
                        ScrollView {
                            ForEach(component.texts.keys.sorted(), id: \.self) { file in
                                Text(file).font(.headline)
                                Text(component.texts[file] ?? "").font(.footnote).textSelection(.enabled)
                            }.padding()
                        }.navigationTitle(component.name)
                    }
                }
            }.navigationTitle("Licences")
        }.onAppear {
            do {
                let list = Bundle.main.bundleURL.appending(path: "licences.json")
                components = try JSONDecoder().decode([Component].self, from: Data(contentsOf: list))
            } catch {
                failed = error.localizedDescription
            }
        }
    }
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
    @State private var kind = Kind.object
    @State private var side = 0
    @State private var picture: URL?
    @State private var ends: [CGPoint] = []
    @State private var length = 0.0
    @State private var limits: [String: String] = [:]
    @State private var application: Application?
    @State private var working = false
    @State private var listing = false

    var body: some View {
        Form {
            PhotosPicker("Photographs", selection: $picked, matching: .images).disabled(working)
            if !copies.isEmpty {
                Picker("Mark", selection: $kind) {
                    ForEach(Kind.allCases, id: \.self) { Text($0.rawValue) }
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
            Button("Make") {
                made = format
                guard let chosen = try? choices() else { return }
                run { try $0.submit(chosen).toString() }
            }.disabled(copies.isEmpty || working)
            if working { Button("Cancel") { application?.cancel() } }
            Text(shown).accessibilityIdentifier("status")
            if let picture {
                Section("Set the scale: tap both ends of a length that you measured on the object") {
                    Picker("Seen from", selection: $side) {
                        Text("the front").tag(0)
                        Text("the side").tag(1)
                        Text("above").tag(2)
                    }.onChange(of: side) { showObject() }
                    tappable("The object", picture, dots: ends.map { ($0, .blue) }) { if ends.count < 2 { ends.append($0) } }
                    TextField("Its length in millimetres", value: $length, format: .number).keyboardType(.decimalPad)
                    Button("Set the scale") {
                        let (view, picked, millimetres) = (UInt(side), ends, length)
                        run {
                            let places = RustVec<Double>()
                            for end in picked { places.push(value: end.x); places.push(value: end.y) }
                            return try $0.measure(view, places, millimetres).toString()
                        }
                    }.disabled(ends.count < 2 || length <= 0)
                }
            }
            ForEach(ways) { way in
                Button(way.words) {
                    if way.action == "export-stl" { made = "stl" }
                    run { try $0.take(way.action).toString() }
                }
            }
            if let written {
                ShareLink("Save the file", item: written)
                Text("The file is handed over to the application that you choose, which does not say whether it was saved. Save it again if it did not arrive.")
            }
            Button("Licences") { listing = true }
        }.onChange(of: picked) { Task { await take() } }.sheet(isPresented: $listing) { LicencesView() }
    }

    /// The choices as the application reads them.
    private func choices() throws -> String {
        let placed = marks.filter { $0.kind != .region }.map { ["photo": $0.photo, "place": [$0.place.x, $0.place.y], "foreground": $0.kind == .object] as [String: Any] }
        let corners = Dictionary(grouping: marks.filter { $0.kind == .region }, by: \.photo)
        let regions = corners.map { ["photo": $0.key, "corners": $0.value.map { [$0.place.x, $0.place.y] }] as [String: Any] }
        let printer = limits.compactMapValues { text in Double(text) }
        let chosen: [String: Any] = ["mode": mode, "route": route.isEmpty ? NSNull() : route, "format": format, "depth": depth, "markerSide": marker, "markerLevel": level, "marks": placed, "regions": regions, "printer": printer]
        return String(decoding: try JSONSerialization.data(withJSONObject: chosen), as: UTF8.self)
    }

    /// Lets the application work away from the screen, which stays free to cancel the job, and shows how the job then stands and what the user can do about it.
    private func run(_ work: @escaping (Application) throws -> String) {
        written = nil
        ways = []
        picture = nil
        shown = "Working."
        do {
            let application = try opened()
            let target = URL.documentsDirectory.appending(path: "solid.\(made)")
            working = true
            DispatchQueue.global(qos: .userInitiated).async {
                let ended = Result {
                    let status = try JSONDecoder().decode(Status.self, from: Data(work(application).utf8))
                    if status.state == "completed" { _ = try application.export_to(target.path) }
                    return status
                }
                DispatchQueue.main.async { finished(ended, target) }
            }
        } catch {
            shown = words(error)
        }
    }

    /// Shows how a job has ended.
    private func finished(_ ended: Result<Status, Error>, _ target: URL) {
        working = false
        switch ended {
        case .success(let status):
            shown = ([status.state, status.diagnostic].compactMap { $0 } + status.said).joined(separator: "\n")
            ways = status.ways
            if status.measurable { showObject() }
            if status.state == "completed" { written = target }
        case .failure(let error):
            shown = words(error)
        }
    }

    /// What an error says, which the application gives as a text of its own.
    private func words(_ error: Error) -> String {
        (error as? RustString)?.toString() ?? error.localizedDescription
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
        } catch {
            shown = words(error)
        }
    }

    /// Shows the solid from the chosen side, to pick the ends of a length on it.
    private func showObject() {
        ends = []
        do {
            let file = URL.cachesDirectory.appending(path: "\(UUID().uuidString).bmp")
            _ = try opened().object(UInt(side), file.path)
            picture = file
        } catch {
            shown = words(error)
        }
    }

    /// A photograph on which a tap marks what is chosen.
    private func photograph(_ number: Int, _ copy: URL) -> some View {
        tappable("Photograph \(number + 1)", copy, dots: marks.filter { $0.photo == number }.map { ($0.place, $0.kind.colour) }) {
            marks.append(Mark(photo: number, place: $0, kind: kind))
        }
    }

    /// A picture from a file, on which a tap gives its place as shares of the sides, with dots at such places.
    private func tappable(_ name: String, _ file: URL, dots: [(CGPoint, Color)], tapped: @escaping (CGPoint) -> Void) -> some View {
        AsyncImage(url: file) { image in
            image.resizable().scaledToFit().overlay {
                GeometryReader { area in
                    Color.clear.contentShape(Rectangle()).onTapGesture { place in
                        tapped(CGPoint(x: place.x / area.size.width, y: place.y / area.size.height))
                    }
                    ForEach(Array(dots.enumerated()), id: \.offset) { _, dot in
                        Circle().fill(dot.1).frame(width: 12, height: 12).allowsHitTesting(false)
                            .position(x: dot.0.x * area.size.width, y: dot.0.y * area.size.height)
                    }
                }
            }
        } placeholder: { ProgressView() }
        .accessibilityLabel(name)
    }

    private func opened() throws -> Application {
        if let application { return application }
        let made = try Application.open(URL.applicationSupportDirectory.path, Bundle.main.privateFrameworksPath ?? "")
        application = made
        return made
    }
}
