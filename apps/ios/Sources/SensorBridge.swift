import ARKit

/// A live frame as the core reads it (`crates/ingestion-calibration/src/sensor_frames.rs`): the bytes and numbers of ARKit, unchanged.
struct RawSensorFrame {
    var sensorModel: String
    var depthWidth: Int
    var depthHeight: Int
    var imageWidth: Int
    var imageHeight: Int
    var intrinsics: [Double]
    var depth: [UInt8]
    var pose: [Double]
}

/// Copies a live frame into a plain structure, or `nil` where the frame carries no depth. It converts nothing (`A-025`): the harness hands the core a `RawSensorFrame` of its own, since ARKit offers no way to construct an `ARFrame`.
func copySensorFrame(_ frame: ARFrame, sensorModel: String) -> RawSensorFrame? {
    guard let map = frame.sceneDepth?.depthMap else { return nil }
    CVPixelBufferLockBaseAddress(map, .readOnly)
    defer { CVPixelBufferUnlockBaseAddress(map, .readOnly) }
    guard let base = CVPixelBufferGetBaseAddress(map) else { return nil }
    let width = CVPixelBufferGetWidth(map)
    let height = CVPixelBufferGetHeight(map)
    let stride = CVPixelBufferGetBytesPerRow(map)
    let row = width * MemoryLayout<Float32>.size
    var depth: [UInt8] = []
    depth.reserveCapacity(row * height)
    for line in 0..<height {
        depth.append(contentsOf: UnsafeRawBufferPointer(start: base + line * stride, count: row))
    }
    let k = frame.camera.intrinsics
    let t = frame.camera.transform
    return RawSensorFrame(
        sensorModel: sensorModel,
        depthWidth: width,
        depthHeight: height,
        imageWidth: Int(frame.camera.imageResolution.width),
        imageHeight: Int(frame.camera.imageResolution.height),
        intrinsics: [k[0][0], k[1][1], k[2][0], k[2][1]].map(Double.init),
        depth: depth,
        pose: [t.columns.0, t.columns.1, t.columns.2, t.columns.3].flatMap { [$0.x, $0.y, $0.z, $0.w] }.map(Double.init)
    )
}

extension Application {
    /// Takes a frame with the photograph that was handed over last.
    func takeFrame(_ frame: RawSensorFrame) throws {
        func vector<T: Vectorizable>(_ values: [T]) -> RustVec<T> {
            let made = RustVec<T>()
            for value in values { made.push(value: value) }
            return made
        }
        _ = try add_sensor_frame(frame.sensorModel, UInt(frame.depthWidth), UInt(frame.depthHeight), UInt(frame.imageWidth), UInt(frame.imageHeight), vector(frame.intrinsics), vector(frame.depth), vector(frame.pose))
    }
}
