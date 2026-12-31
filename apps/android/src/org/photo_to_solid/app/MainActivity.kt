package org.photo_to_solid.app

import android.app.Activity
import android.content.Intent
import android.graphics.Color
import android.graphics.drawable.ShapeDrawable
import android.graphics.drawable.shapes.OvalShape
import android.net.Uri
import android.os.Bundle
import android.text.InputType
import android.text.util.Linkify
import android.view.MotionEvent
import android.widget.ArrayAdapter
import android.widget.Button
import android.widget.CheckBox
import android.widget.EditText
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.RadioButton
import android.widget.RadioGroup
import android.widget.ScrollView
import android.widget.Spinner
import android.widget.TextView
import java.io.File
import kotlin.concurrent.thread
import org.json.JSONArray
import org.json.JSONObject
import org.photo_to_solid.photo_to_solid.Application
import org.photo_to_solid.photo_to_solid.Failure

private const val PICK_PHOTOS = 1
private const val SAVE_FILE = 2

/** Half the side of the dot that shows a mark, in pixels. */
private const val DOT = 12

/** The routes of A-008, the first of which leaves the choice to the application. */
private val ROUTES = listOf("chosen from the photographs", "measured", "sparse-view", "single-image", "relief")

/** What the terms of ARCore require the application to tell its users, where they see it on the main screen (user decision D5). */
private val ARCORE_NOTICE = """This app includes ARCore functionality provided by Google. Use of ARCore functionality is subject to the current Google Terms of Service (https://policies.google.com/terms) and Google Privacy Policy (https://policies.google.com/privacy).

This application runs on Google Play Services for AR (ARCore), which is provided by Google and governed by the Google Privacy Policy (https://policies.google.com/privacy)."""

/** The Android shell of `A-032`: it picks photographs, hands them to the application through the bindings, and shows what comes back. */
class MainActivity : Activity() {
    private val application by lazy { Application.open(filesDir.path, applicationInfo.nativeLibraryDir, "${applicationInfo.nativeLibraryDir}/libprogram.so").getOrThrow() }
    private var taken = 0
    private val marks = mutableListOf<JSONObject>()
    private lateinit var views: LinearLayout
    private lateinit var ways: LinearLayout
    private var made = "3mf"
    private lateinit var side: RadioGroup
    private lateinit var limits: Map<String, EditText>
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
        side = RadioGroup(this).apply {
            orientation = LinearLayout.HORIZONTAL
            for ((number, name) in listOf("Mark the object", "Mark the background").withIndex()) addView(RadioButton(this@MainActivity).apply { id = number + 1; text = name })
            check(1)
        }
        views = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        ways = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        limits = mapOf(
            "wallMin" to length("Thinnest wall in millimetres"),
            "overhangMax" to length("Steepest overhang in degrees from vertical"),
            "bodiesMax" to length("Most separate bodies"),
            "toppleMin" to length("Smallest angle at which it may topple, in degrees"),
        )
        shown = TextView(this)
        save = button("Save the file") { askWhereToSave() }.apply { isEnabled = false }
        val notice = TextView(this).apply {
            text = ARCORE_NOTICE
            Linkify.addLinks(this, Linkify.WEB_URLS)
        }
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
        }
        listOf(button("Photographs") { pick() }, side, views, mode, route, depth, marker, level, format, *limits.values.toTypedArray(), button("Make") { make() }, ways, shown, save, notice).forEach(column::addView)
        setContentView(ScrollView(this).apply {
            // The system draws its bars over the application, so what scrolls stays between them.
            fitsSystemWindows = true
            addView(column)
        })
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
        val intent = Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("application/octet-stream").putExtra(Intent.EXTRA_TITLE, "solid.$made")
        startActivityForResult(intent, SAVE_FILE)
    }

    private fun written() = File(cacheDir, "solid.$made")

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (resultCode != RESULT_OK || data == null) return
        when (requestCode) {
            PICK_PHOTOS -> {
                val several = data.clipData
                take(if (several == null) listOfNotNull(data.data) else (0 until several.itemCount).map { several.getItemAt(it).uri })
            }
            SAVE_FILE -> data.data?.let { target ->
                contentResolver.openOutputStream(target)?.use { output -> written().inputStream().use { it.copyTo(output) } }
            }
        }
    }

    /** Hands the photographs to the application, and shows the copies that it makes of them. */
    @OptIn(ExperimentalUnsignedTypes::class)
    private fun take(photographs: List<Uri>) {
        marks.clear()
        views.removeAllViews()
        thread {
            try {
                application.clear()
                val copies = photographs.mapIndexed { number, uri ->
                    val bytes = contentResolver.openInputStream(uri)?.use { it.readBytes() } ?: ByteArray(0)
                    application.addPhoto("photograph-$number", bytes.asUByteArray())
                    File(cacheDir, "preview-$number.bmp").also { application.preview(number.toULong(), it.path).getOrThrow() }
                }
                runOnUiThread {
                    copies.forEachIndexed { number, copy -> views.addView(markable(number, copy)) }
                    taken = copies.size
                    shown.text = "$taken chosen"
                }
            } catch (failure: Failure) {
                runOnUiThread { shown.text = failure.reason() }
            }
        }
    }

    /** A photograph on which a tap marks the object or the background. */
    private fun markable(number: Int, copy: File) = ImageView(this).apply {
        contentDescription = "Photograph ${number + 1}"
        adjustViewBounds = true
        // The view keeps what it has read under the address, which is the same for the next photograph.
        setImageURI(null)
        setImageURI(Uri.fromFile(copy))
        setOnTouchListener { view, event ->
            if (event.action == MotionEvent.ACTION_UP) {
                val foreground = side.checkedRadioButtonId == 1
                val place = listOf(event.x / view.width, event.y / view.height).map { it.toDouble().coerceIn(0.0, 1.0) }
                marks += JSONObject().put("photo", number).put("place", JSONArray(place)).put("foreground", foreground)
                val dot = ShapeDrawable(OvalShape()).apply { paint.color = if (foreground) Color.GREEN else Color.RED }
                val (x, y) = event.x.toInt() to event.y.toInt()
                dot.setBounds(x - DOT, y - DOT, x + DOT, y + DOT)
                view.overlay.add(dot)
                view.performClick()
            }
            true
        }
    }

    private fun number(field: EditText): Any = field.text.toString().toDoubleOrNull() ?: JSONObject.NULL

    private fun make() {
        val chosenRoute = if (route.selectedItemPosition == 0) JSONObject.NULL else route.selectedItem
        val choices = JSONObject()
            .put("mode", mode.selectedItem)
            .put("route", chosenRoute)
            .put("format", format.selectedItem)
            .put("depth", number(depth))
            .put("markerSide", number(marker))
            .put("markerLevel", level.isChecked)
            .put("marks", JSONArray(marks))
            .put("printer", JSONObject(limits.mapValues { (name, field) -> if (name == "bodiesMax") field.text.toString().toIntOrNull() ?: JSONObject.NULL else number(field) }))
            .toString()
        made = format.selectedItem as String
        run { application.submit(choices).getOrThrow() }
    }

    /** Lets the application work, and shows how the job then stands, with a button for each thing that the user can do about it. */
    private fun run(work: () -> String) {
        save.isEnabled = false
        ways.removeAllViews()
        shown.text = "Working."
        thread {
            try {
                val status = JSONObject(work())
                val completed = status.getString("state") == "completed"
                val said = status.getJSONArray("said")
                val offered = status.getJSONArray("ways")
                val lines = listOf(status.getString("state"), if (status.isNull("diagnostic")) null else status.getString("diagnostic")) + (0 until said.length()).map(said::getString)
                if (completed) application.exportTo(written().path).getOrThrow()
                runOnUiThread {
                    shown.text = lines.filterNotNull().joinToString("\n")
                    save.isEnabled = completed
                    (0 until offered.length()).map(offered::getJSONObject).forEach { way ->
                        val action = way.getString("action")
                        ways.addView(button(way.getString("words")) {
                            if (action == "export-stl") made = "stl"
                            run { application.take(action).getOrThrow() }
                        })
                    }
                }
            } catch (failure: Failure) {
                runOnUiThread { shown.text = failure.reason() }
            }
        }
    }
}
