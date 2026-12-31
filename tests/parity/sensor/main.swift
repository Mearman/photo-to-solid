import Foundation

/// Hands rendered frames of ARKit to the bridge of the application, since ARKit offers no way to make a frame, and writes what the core then read of each: `harness FRAMES VIEWS FOLDER`.
func bytes(_ hex: String) -> [UInt8] {
    let digits = Array(hex.utf8).map { UInt8($0 < 58 ? $0 - 48 : $0 - 87) }
    return stride(from: 0, to: digits.count, by: 2).map { digits[$0] << 4 | digits[$0 + 1] }
}

struct Given: Decodable {
    var sensor_model: String
    var width: Int
    var height: Int
    var image_width: Int
    var image_height: Int
    var intrinsics: [Double]
    var depth: String
    var pose: [Double]
}

do {
    let given = try JSONDecoder().decode([Given].self, from: Data(contentsOf: URL(filePath: CommandLine.arguments[1])))
    let application = try Application.open(CommandLine.arguments[3], "")
    let views = try given.map { frame in
        application.add_photo("rendered", RustVec<UInt8>())
        try application.takeFrame(RawSensorFrame(sensorModel: frame.sensor_model, depthWidth: frame.width, depthHeight: frame.height, imageWidth: frame.image_width, imageHeight: frame.image_height, intrinsics: frame.intrinsics, depth: bytes(frame.depth), pose: frame.pose))
        return try application.sensor_view().toString()
    }
    try "[\(views.joined(separator: ","))]".write(toFile: CommandLine.arguments[2], atomically: true, encoding: .utf8)
} catch let error as RustString {
    fatalError(error.toString())
}
