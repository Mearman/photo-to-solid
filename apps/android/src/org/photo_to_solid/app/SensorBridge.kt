package org.photo_to_solid.app

import android.media.Image
import com.google.ar.core.Camera
import org.photo_to_solid.photo_to_solid.Application

/** A live frame as the core reads it (`crates/ingestion-calibration/src/sensor_frames.rs`): the bytes and numbers of ARCore, unchanged. */
class RawSensorFrame(
    val sensorModel: String,
    val depthWidth: Int,
    val depthHeight: Int,
    val imageWidth: Int,
    val imageHeight: Int,
    val intrinsics: DoubleArray,
    val depth: ByteArray,
    val pose: DoubleArray,
)

/**
 * Copies a live depth image and its camera into a plain structure. It converts nothing (`A-025`): the harness hands the core a `RawSensorFrame` of its own.
 *
 * @param depthImage what `Frame.acquireDepthImage16Bits` gave. The caller closes it.
 */
fun copySensorFrame(depthImage: Image, camera: Camera, sensorModel: String): RawSensorFrame {
    val plane = depthImage.planes[0]
    val row = depthImage.width * 2
    val depth = ByteArray(row * depthImage.height)
    val buffer = plane.buffer.duplicate()
    for (line in 0 until depthImage.height) {
        buffer.position(line * plane.rowStride)
        buffer.get(depth, line * row, row)
    }
    val intrinsics = camera.imageIntrinsics
    val (fx, fy) = intrinsics.focalLength
    val (cx, cy) = intrinsics.principalPoint
    val (imageWidth, imageHeight) = intrinsics.imageDimensions
    val pose = camera.pose
    return RawSensorFrame(
        sensorModel,
        depthImage.width,
        depthImage.height,
        imageWidth,
        imageHeight,
        doubleArrayOf(fx.toDouble(), fy.toDouble(), cx.toDouble(), cy.toDouble()),
        depth,
        doubleArrayOf(
            pose.tx().toDouble(), pose.ty().toDouble(), pose.tz().toDouble(),
            pose.qx().toDouble(), pose.qy().toDouble(), pose.qz().toDouble(), pose.qw().toDouble(),
        ),
    )
}

/** Hands a frame to the application, with the photograph that it was given last. */
@OptIn(ExperimentalUnsignedTypes::class)
fun Application.takeFrame(frame: RawSensorFrame) {
    addSensorFrame(
        frame.sensorModel,
        frame.depthWidth.toULong(),
        frame.depthHeight.toULong(),
        frame.imageWidth.toULong(),
        frame.imageHeight.toULong(),
        frame.intrinsics,
        frame.depth.asUByteArray(),
        frame.pose,
    ).getOrThrow()
}
