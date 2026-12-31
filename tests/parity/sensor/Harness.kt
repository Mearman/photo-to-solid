package org.photo_to_solid.harness

import android.app.Activity
import android.app.Instrumentation
import android.os.Bundle
import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.photo_to_solid.app.RawSensorFrame
import org.photo_to_solid.app.takeFrame
import org.photo_to_solid.photo_to_solid.Application

private fun JSONArray.numbers() = DoubleArray(length()) { getDouble(it) }

private fun bytes(hex: String) = ByteArray(hex.length / 2) { hex.substring(2 * it, 2 * it + 2).toInt(16).toByte() }

/** Runs in the process of the installed application, and hands rendered frames of ARCore to its bridge, since ARCore offers no way to make a frame. It writes what the core then read of each. */
class Harness : Instrumentation() {
    override fun onCreate(arguments: Bundle?) {
        super.onCreate(arguments)
        start()
    }

    @OptIn(ExperimentalUnsignedTypes::class)
    override fun onStart() {
        val given = File(targetContext.filesDir, "frames.json").readText()
        val folder = targetContext.applicationInfo.nativeLibraryDir
        val application = Application.open(File(targetContext.filesDir, "harness").path, folder, "$folder/libprogram.so").getOrThrow()
        val frames = JSONArray(given)
        val read = (0 until frames.length()).map(frames::getJSONObject).map { frame ->
            application.addPhoto("rendered", UByteArray(0))
            application.takeFrame(
                RawSensorFrame(
                    frame.getString("sensor_model"),
                    frame.getInt("width"),
                    frame.getInt("height"),
                    frame.getInt("image_width"),
                    frame.getInt("image_height"),
                    frame.getJSONArray("intrinsics").numbers(),
                    bytes(frame.getString("depth")),
                    frame.getJSONArray("pose").numbers(),
                ),
            )
            JSONObject(application.sensorView().getOrThrow())
        }
        File(targetContext.filesDir, "views.json").writeText(JSONArray(read).toString())
        finish(Activity.RESULT_OK, Bundle())
    }
}
