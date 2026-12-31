package org.photo_to_solid.app

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.text.InputType
import android.text.util.Linkify
import android.widget.ArrayAdapter
import android.widget.Button
import android.widget.CheckBox
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.Spinner
import android.widget.TextView
import org.photo_to_solid.photo_to_solid.Application
import org.photo_to_solid.photo_to_solid.Failure
import org.json.JSONObject
import java.io.File
import kotlin.concurrent.thread

private const val PICK_PHOTOS = 1
private const val SAVE_FILE = 2

/** The routes of A-008, the first of which leaves the choice to the application. */
private val ROUTES = listOf("chosen from the photographs", "measured", "sparse-view", "single-image", "relief")

/** What the terms of ARCore require the application to tell its users, where they see it on the main screen (user decision D5). */
private val ARCORE_NOTICE = """This app includes ARCore functionality provided by Google. Use of ARCore functionality is subject to the current Google Terms of Service (https://policies.google.com/terms) and Google Privacy Policy (https://policies.google.com/privacy).

This application runs on Google Play Services for AR (ARCore), which is provided by Google and governed by the Google Privacy Policy (https://policies.google.com/privacy)."""

/** The Android shell of `A-032`: it picks photographs, hands them to the application through the bindings, and shows what comes back. */
class MainActivity : Activity() {
    private val application by lazy { Application.open(filesDir.path, applicationInfo.nativeLibraryDir, "${applicationInfo.nativeLibraryDir}/libprogram.so").getOrThrow() }
    private var picked = listOf<Uri>()
    private lateinit var mode: Spinner
    private lateinit var route: Spinner
    private lateinit var format: Spinner
    private lateinit var depth: EditText
    private lateinit var marker: EditText
    private lateinit var level: CheckBox
    private lateinit var shown: TextView
    private lateinit var save: Button

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        mode = choice(listOf("parametric", "organic", "hybrid"))
        route = choice(ROUTES)
        format = choice(listOf("3mf", "stl", "step"))
        depth = length("Depth in millimetres")
        marker = length("Side of the printed marker in millimetres")
        level = CheckBox(this).apply { text = "The marker lies level with the face of the part that the photo shows" }
        shown = TextView(this)
        save = button("Save the file") { askWhereToSave() }.apply { isEnabled = false }
        val notice = TextView(this).apply {
            text = ARCORE_NOTICE
            Linkify.addLinks(this, Linkify.WEB_URLS)
        }
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            fitsSystemWindows = true
        }
        listOf(button("Photographs") { pick() }, mode, route, depth, marker, level, format, button("Make") { make() }, shown, save, notice).forEach(column::addView)
        setContentView(column)
    }

    private fun choice(values: List<String>) = Spinner(this).apply { adapter = ArrayAdapter(this@MainActivity, android.R.layout.simple_spinner_dropdown_item, values) }

    private fun length(label: String) = EditText(this).apply {
        hint = label
        inputType = InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_DECIMAL
    }

    private fun button(label: String, action: () -> Unit) = Button(this).apply {
        text = label
        setOnClickListener { action() }
    }

    private fun pick() {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("image/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        startActivityForResult(intent, PICK_PHOTOS)
    }

    private fun askWhereToSave() {
        val intent = Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("application/octet-stream").putExtra(Intent.EXTRA_TITLE, "solid.${format.selectedItem}")
        startActivityForResult(intent, SAVE_FILE)
    }

    private fun written() = File(cacheDir, "solid.${format.selectedItem}")

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (resultCode != RESULT_OK || data == null) return
        when (requestCode) {
            PICK_PHOTOS -> {
                val several = data.clipData
                picked = if (several == null) listOfNotNull(data.data) else (0 until several.itemCount).map { several.getItemAt(it).uri }
                shown.text = "${picked.size} chosen"
            }
            SAVE_FILE -> data.data?.let { target ->
                contentResolver.openOutputStream(target)?.use { output -> written().inputStream().use { it.copyTo(output) } }
            }
        }
    }

    @OptIn(ExperimentalUnsignedTypes::class)
    private fun make() {
        save.isEnabled = false
        shown.text = "Working."
        val chosenRoute = if (route.selectedItemPosition == 0) JSONObject.NULL else route.selectedItem
        val choices = JSONObject()
            .put("mode", mode.selectedItem)
            .put("route", chosenRoute)
            .put("format", format.selectedItem)
            .put("depth", depth.text.toString().toDoubleOrNull() ?: JSONObject.NULL)
            .put("markerSide", marker.text.toString().toDoubleOrNull() ?: JSONObject.NULL)
            .put("markerLevel", level.isChecked)
            .toString()
        val photographs = picked
        thread {
            try {
                photographs.forEachIndexed { number, uri ->
                    val bytes = contentResolver.openInputStream(uri)?.use { it.readBytes() } ?: return@forEachIndexed
                    application.addPhoto("photograph-$number", bytes.asUByteArray())
                }
                val status = application.submit(choices).getOrThrow()
                val completed = status == "completed"
                if (completed) application.exportTo(written().path).getOrThrow()
                runOnUiThread {
                    shown.text = status
                    save.isEnabled = completed
                }
            } catch (failure: Failure) {
                runOnUiThread { shown.text = failure.reason() }
            }
        }
    }
}
