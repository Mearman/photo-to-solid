package org.photo_to_solid.app

import android.annotation.SuppressLint
import android.app.Activity
import android.app.ActivityManager
import android.app.AlertDialog
import android.content.Intent
import android.graphics.Color
import android.graphics.drawable.Drawable
import android.graphics.drawable.ShapeDrawable
import android.graphics.drawable.shapes.OvalShape
import android.net.Uri
import android.os.Bundle
import android.text.InputType
import android.text.util.Linkify
import android.view.MotionEvent
import android.view.View
import android.widget.AdapterView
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
import java.io.IOException
import kotlin.concurrent.thread
import org.json.JSONArray
import org.json.JSONObject
import org.photo_to_solid.photo_to_solid.Application
import org.photo_to_solid.photo_to_solid.Failure

private const val PICK_PHOTOS = 1
private const val SAVE_FILE = 2
private const val BRING_JOB = 3

/** Half the side of the dot that shows a mark, in pixels. */
private const val DOT = 12

/** The choice that leaves the component to the application. */
private const val BEST = "the best that is on this device"

/** The routes of A-008, the first of which leaves the choice to the application. */
private val ROUTES = listOf("chosen from the photographs", "measured", "sparse-view", "single-image", "relief")

/** The sides of the object that a photograph can show, by the names that the application reads. */
private val SIDES = listOf("" to "Shows no side in particular", "front" to "Shows the front", "back" to "Shows the back", "left" to "Shows the left side", "right" to "Shows the right side", "above" to "Shows the top, with the front at the bottom", "below" to "Shows the underside, with the front at the top")

/** What a tap on a photograph marks. */
private val KINDS = listOf("Mark the object", "Mark the background", "Mark the corners of a region with exact faces", "Mark the corners of a rectangle in the face of the part, in order", "Mark both ends of a length, in the same order on two photographs")

/** The colours of the dots that show what was marked. */
private val COLOURS = listOf(Color.GREEN, Color.RED, Color.BLUE, Color.YELLOW, Color.MAGENTA)

/** What the terms of ARCore require the application to tell its users, where they see it on the main screen (user decision D5). */
private val ARCORE_NOTICE = """This app includes ARCore functionality provided by Google. Use of ARCore functionality is subject to the current Google Terms of Service (https://policies.google.com/terms) and Google Privacy Policy (https://policies.google.com/privacy).

This application runs on Google Play Services for AR (ARCore), which is provided by Google and governed by the Google Privacy Policy (https://policies.google.com/privacy)."""

/** The Android shell of `A-032`: it picks photographs, hands them to the application through the bindings, and shows what comes back. */
class MainActivity : Activity() {
    private val application by lazy { Application.open(filesDir.path, applicationInfo.nativeLibraryDir, tables().path, "${applicationInfo.nativeLibraryDir}/libprogram.so").getOrThrow() }
    private var taken = 0
    private val marks = mutableListOf<JSONObject>()
    private val rectangle = mutableListOf<Pair<Int, List<Double>>>()
    private val lengths = mutableListOf<Pair<Int, List<Double>>>()
    private val sides = mutableListOf<Spinner?>()
    private lateinit var ratio: EditText
    private lateinit var marked: EditText
    private lateinit var times: Map<String, EditText>
    private var saving: () -> File = { written() }
    private val regions = sortedMapOf<Int, MutableList<List<Double>>>()
    private val ends = mutableListOf<List<Double>>()
    private lateinit var seenFrom: Spinner
    private lateinit var picture: LinearLayout
    private lateinit var length: EditText
    private lateinit var measuring: LinearLayout
    private lateinit var views: LinearLayout
    private lateinit var ways: LinearLayout
    @Volatile private var made = ""
    private lateinit var side: RadioGroup
    private lateinit var limits: Map<String, EditText>
    private lateinit var mode: Spinner
    private lateinit var route: Spinner
    private lateinit var format: Spinner
    private lateinit var component: Spinner
    private lateinit var download: Button
    private lateinit var retries: LinearLayout
    /** The neural components that the application offers, in the order of their choice. */
    private var offered = listOf<JSONObject>()
    private lateinit var depth: EditText
    private lateinit var marker: EditText
    private lateinit var level: CheckBox
    private lateinit var shown: TextView
    private lateinit var save: Button
    private lateinit var delivered: TextView
    private lateinit var cancel: Button
    /** What takes no input while a job runs. */
    private lateinit var form: List<View>

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        mode = choice(listOf("parametric", "organic", "hybrid"))
        route = choice(ROUTES)
        format = choice(listOf("3mf", "stl", "step"))
        component = choice(listOf(BEST))
        download = button("Download it") { chosen()?.getString("id")?.let { id -> fetch(id) { application.download(id).getOrThrow() } } }.apply { visibility = View.GONE }
        retries = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        component.onItemSelectedListener = object : AdapterView.OnItemSelectedListener {
            override fun onItemSelected(parent: AdapterView<*>?, view: View?, position: Int, id: Long) = offerDownload()

            override fun onNothingSelected(parent: AdapterView<*>?) = Unit
        }
        depth = length("Depth in millimetres")
        marker = length("Side of the printed marker in millimetres")
        level = CheckBox(this).apply { text = "The marker lies level with the face of the part that the photo shows" }
        side = RadioGroup(this).apply {
            orientation = LinearLayout.VERTICAL
            for ((number, name) in KINDS.withIndex()) addView(RadioButton(this@MainActivity).apply { id = number + 1; text = name })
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
        ratio = length("First side of the rectangle divided by its second one")
        marked = length("Marked length in millimetres")
        times = mapOf("heartbeat" to length("Seconds that a stage may stay silent"), "stage" to length("Seconds that a stage may take"), "exactExport" to length("Seconds that a STEP export may take"))
        shown = TextView(this)
        length = length("Its length in millimetres")
        picture = LinearLayout(this)
        seenFrom = choice(listOf("Seen from the front", "Seen from the side", "Seen from above"))
        seenFrom.onItemSelectedListener = object : AdapterView.OnItemSelectedListener {
            override fun onItemSelected(parent: AdapterView<*>?, view: View?, position: Int, id: Long) {
                if (measuring.visibility == View.VISIBLE) showObject()
            }

            override fun onNothingSelected(parent: AdapterView<*>?) = Unit
        }
        measuring = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
            val told = TextView(this@MainActivity).apply { text = "Set the scale: tap both ends of a length that you measured on the object" }
            listOf(told, seenFrom, picture, length, button("Set the scale") { measure() }).forEach(::addView)
        }
        save = button("Save the file") { askWhereToSave() }.apply { isEnabled = false }
        delivered = TextView(this)
        val notice = TextView(this).apply {
            text = ARCORE_NOTICE
            Linkify.addLinks(this, Linkify.WEB_URLS)
        }
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
        }
        cancel = button("Cancel") { application.cancel() }.apply { visibility = View.GONE }
        form = listOf(button("Photographs") { pick() }, ratio, marked, mode, route, component, download, retries, depth, marker, level, format, *limits.values.toTypedArray(), *times.values.toTypedArray(), button("Make") { make() }, button("Go on with a job from another device") { askForJob() }, button("Free storage") { run { application.take("storage").getOrThrow() } })
        val (photographs, choices) = form.take(1) to form.drop(1)
        (photographs + listOf(side, views) + choices + listOf(cancel, ways, measuring, shown, save, delivered, notice, button("Licences") { listLicences() })).forEach(column::addView)
        setContentView(ScrollView(this).apply {
            // The system draws its bars over the application, so what scrolls stays between them.
            fitsSystemWindows = true
            addView(column)
        })
        thread { listComponents() }
        // A job that an earlier run left is shown as it stands.
        thread {
            val left = try {
                application.standing().getOrThrow()
            } catch (failure: Failure) {
                runOnUiThread { shown.text = failure.reason() }
                return@thread
            }
            if (left != "null") runOnUiThread { if (shown.text.isEmpty()) run { left } }
        }
    }

    /** The folder of the two files that say what weights the application ships, which it reads from files and not from its package. */
    private fun tables() = File(filesDir, "weights").also { folder ->
        folder.mkdirs()
        for (name in listOf("slots.json", "anchor.json")) {
            assets.open("weights/$name").use { from -> File(folder, name).outputStream().use { from.copyTo(it) } }
        }
    }

    private fun chosen() = offered.getOrNull(component.selectedItemPosition - 1)

    private fun offerDownload() {
        download.visibility = if (chosen()?.getBoolean("stored") == false) View.VISIBLE else View.GONE
    }

    /** Tells the application how much memory is free, which only an activity manager knows, before it decides what fits. */
    private fun tellFreeMemory() {
        val memory = ActivityManager.MemoryInfo()
        getSystemService(ActivityManager::class.java).getMemoryInfo(memory)
        application.tellFreeMemory(memory.availMem.toULong())
    }

    /** Lists the components that this device can hold, and each weight whose download failed, which only the user asks for again (A-118). Runs on a thread of its own. */
    private fun listComponents() {
        try {
            tellFreeMemory()
            val listed = JSONArray(application.components().getOrThrow())
            runOnUiThread {
                val picked = chosen()?.getString("id")
                offered = (0 until listed.length()).map(listed::getJSONObject)
                val names = listOf(BEST) + offered.map { if (it.getBoolean("stored")) it.getString("id") else "${it.getString("id")} (needs a download)" }
                component.adapter = ArrayAdapter(this, android.R.layout.simple_spinner_dropdown_item, names)
                component.setSelection(offered.indexOfFirst { it.getString("id") == picked } + 1)
                retries.removeAllViews()
                for (entry in offered) {
                    val failed = entry.getJSONArray("failed")
                    for (weight in (0 until failed.length()).map(failed::getString)) {
                        retries.addView(button("Try the download of $weight again") { fetch(weight) { application.retry(weight).getOrThrow() } })
                    }
                }
                offerDownload()
            }
        } catch (failure: Failure) {
            runOnUiThread { shown.text = failure.reason() }
        }
    }

    /** Lets the application fetch what the user asked for. */
    private fun fetch(name: String, work: () -> Unit) {
        shown.text = "Downloading $name."
        busy(true)
        cancel.visibility = View.GONE
        thread {
            val ended = try {
                tellFreeMemory()
                work()
                "$name is on this device."
            } catch (failure: Failure) {
                failure.reason()
            }
            runOnUiThread {
                busy(false)
                shown.text = ended
            }
            listComponents()
        }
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

    /** Asks for the place of a file, which `source` gives once the user has chosen it. */
    private fun askWhereToSave(name: String = "solid.$made", source: () -> File = { written() }) {
        saving = source
        val intent = Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("application/octet-stream").putExtra(Intent.EXTRA_TITLE, name)
        startActivityForResult(intent, SAVE_FILE)
    }

    private fun askForJob() {
        startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*"), BRING_JOB)
    }

    /** Hands a job that another device saved to the application. */
    private fun bring(uri: Uri) = run {
        val copy = File(cacheDir, "brought.p2s-job")
        val input = contentResolver.openInputStream(uri) ?: throw IOException("the file cannot be read")
        input.use { from -> copy.outputStream().use { from.copyTo(it) } }
        try {
            application.bring(copy.path).getOrThrow()
        } finally {
            copy.delete()
        }
    }

    /** Lists every component of the application, and shows the licence texts of the one that the user picks (A-044). */
    private fun listLicences() {
        val listed = JSONArray(assets.open("licences.json").use { it.readBytes().decodeToString() })
        val components = (0 until listed.length()).map(listed::getJSONObject)
        val names = components.map { if (it.isNull("licence")) it.getString("name") else "${it.getString("name")}: ${it.getString("licence")}" }
        AlertDialog.Builder(this).setTitle("Licences").setItems(names.toTypedArray()) { _, picked ->
            val texts = components[picked].getJSONObject("texts")
            val words = texts.keys().asSequence().joinToString("\n\n") { "$it\n\n${texts.getString(it)}" }
            AlertDialog.Builder(this).setTitle(names[picked]).setMessage(words).setPositiveButton("Close", null).show()
        }.setPositiveButton("Close", null).show()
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
                val ended = try {
                    val output = contentResolver.openOutputStream(target) ?: throw IOException("the place takes no file")
                    output.use { saving().inputStream().use { file -> file.copyTo(it) } }
                    "The file was handed over to $target. Save it again if it is not there."
                } catch (error: IOException) {
                    "The file could not be handed over to $target: ${error.message}"
                } catch (failure: Failure) {
                    "The file could not be written: ${failure.reason()}"
                }
                delivered.text = ended
            }
            BRING_JOB -> data.data?.let(::bring)
        }
    }

    /** Hands the photographs to the application, and shows the copies that it makes of them. */
    @OptIn(ExperimentalUnsignedTypes::class)
    private fun take(photographs: List<Uri>) {
        marks.clear()
        regions.clear()
        rectangle.clear()
        lengths.clear()
        sides.clear()
        views.removeAllViews()
        thread {
            try {
                application.clear()
                val copies = photographs.mapIndexed { number, uri ->
                    val bytes = contentResolver.openInputStream(uri)?.use { it.readBytes() } ?: ByteArray(0)
                    application.addPhoto("photograph-$number", bytes.asUByteArray())
                    // A photograph that cannot be shown takes none of the others with it.
                    try {
                        File(cacheDir, "preview-$number.bmp").also { application.preview(number.toULong(), it.path).getOrThrow() } to ""
                    } catch (failure: Failure) {
                        null to failure.reason()
                    }
                }
                runOnUiThread {
                    copies.forEachIndexed { number, (copy, reason) ->
                        val seen = if (copy == null) null else choice(SIDES.map { it.second })
                        sides += seen
                        views.addView(if (copy == null) TextView(this).apply { text = "Photograph ${number + 1} cannot be shown: $reason" } else markable(number, copy))
                        if (seen != null) views.addView(seen)
                    }
                    taken = copies.size
                    shown.text = "$taken chosen"
                }
            } catch (failure: Failure) {
                runOnUiThread { shown.text = failure.reason() }
            }
        }
    }

    /** A picture from a file, on which a tap leaves a dot and gives its place as shares of the sides. */
    @SuppressLint("ClickableViewAccessibility")
    private fun tappable(name: String, file: File, tapped: (List<Double>) -> Int) = ImageView(this).apply {
        contentDescription = name
        adjustViewBounds = true
        // The view keeps what it has read under an address, which is the same for the next picture.
        setImageDrawable(Drawable.createFromPath(file.path))
        setOnTouchListener { view, event ->
            if (event.action == MotionEvent.ACTION_UP) {
                val colour = tapped(listOf(event.x / view.width, event.y / view.height).map { it.toDouble().coerceIn(0.0, 1.0) })
                val dot = ShapeDrawable(OvalShape()).apply { paint.color = colour }
                val (x, y) = event.x.toInt() to event.y.toInt()
                dot.setBounds(x - DOT, y - DOT, x + DOT, y + DOT)
                view.overlay.add(dot)
            }
            true
        }
    }

    /** A photograph on which a tap marks the object, the background, or the corner of a region. */
    private fun markable(number: Int, copy: File) = tappable("Photograph ${number + 1}", copy) { place ->
        val kind = side.checkedRadioButtonId
        if (kind == 3) regions.getOrPut(number) { mutableListOf() } += place
        else if (kind == 4) rectangle += number to place
        else if (kind == 5) lengths += number to place
        else marks += JSONObject().put("photo", number).put("place", JSONArray(place)).put("foreground", kind == 1)
        COLOURS[kind - 1]
    }

    /** Shows the solid from the chosen side, to pick the ends of a length on it. */
    private fun showObject() {
        val view = seenFrom.selectedItemPosition
        thread {
            try {
                val file = File(cacheDir, "object.bmp").also { application.drawObject(view.toULong(), it.path).getOrThrow() }
                runOnUiThread {
                    ends.clear()
                    picture.removeAllViews()
                    picture.addView(tappable("The object", file) { place ->
                        if (ends.size < 2) ends += place
                        Color.BLUE
                    })
                    measuring.visibility = View.VISIBLE
                }
            } catch (failure: Failure) {
                runOnUiThread { shown.text = failure.reason() }
            }
        }
    }

    private fun measure() {
        val millimetres = length.text.toString().toDoubleOrNull()
        if (ends.size < 2 || millimetres == null) {
            shown.text = "Tap both ends of the length, and enter it."
            return
        }
        val view = seenFrom.selectedItemPosition.toULong()
        val places = ends.flatten().toDoubleArray()
        run { application.measure(view, places, millimetres).getOrThrow() }
    }

    private fun number(field: EditText): Any = field.text.toString().toDoubleOrNull() ?: JSONObject.NULL

    /** The marked rectangle as the application reads it, or null where none was marked. */
    private fun markedRectangle(): Any {
        if (rectangle.isEmpty()) return JSONObject.NULL
        val photos = rectangle.map { it.first }.toSet()
        require(rectangle.size == 4 && photos.size == 1 && number(ratio) != JSONObject.NULL) { "Mark the four corners of the rectangle on one photograph, and enter the ratio of its sides." }
        return JSONObject().put("photo", photos.first()).put("corners", JSONArray(rectangle.map { JSONArray(it.second) })).put("sideRatio", number(ratio))
    }

    /** The marked length, or null. The first tap on a photograph is one end, and the second tap the other. */
    private fun markedLength(): Any {
        if (lengths.isEmpty()) return JSONObject.NULL
        val taps = lengths.groupBy({ it.first }) { JSONObject().put("photo", it.first).put("place", JSONArray(it.second)) }.values.toList()
        require(taps.size == 2 && taps.all { it.size == 2 } && number(marked) != JSONObject.NULL) { "Mark both ends of the length on two photographs, and enter it." }
        return JSONObject().put("millimetres", number(marked)).put("ends", JSONArray(listOf(0, 1).map { end -> JSONArray(taps.map { it[end] }) }))
    }

    private fun make() {
        val (corners, ends) = try {
            markedRectangle() to markedLength()
        } catch (error: IllegalArgumentException) {
            shown.text = error.message
            return
        }
        val chosenRoute = if (route.selectedItemPosition == 0) JSONObject.NULL else route.selectedItem
        val choices = JSONObject()
            .put("mode", mode.selectedItem)
            .put("route", chosenRoute)
            .put("format", format.selectedItem)
            .put("component", chosen()?.getString("id") ?: JSONObject.NULL)
            .put("depth", number(depth))
            .put("markerSide", number(marker))
            .put("markerLevel", level.isChecked)
            .put("marks", JSONArray(marks))
            .put("regions", JSONArray(regions.map { (photo, corners) -> JSONObject().put("photo", photo).put("corners", JSONArray(corners.map(::JSONArray))) }))
            .put("rectangle", corners)
            .put("length", ends)
            .put("sides", JSONArray(sides.withIndex().mapNotNull { (photo, seen) -> SIDES[seen?.selectedItemPosition ?: 0].first.takeIf(String::isNotEmpty)?.let { JSONObject().put("photo", photo).put("side", it) } }))
            .put("timeLimits", JSONObject(times.mapValues { (_, field) -> number(field) }))
            .put("printer", JSONObject(limits.mapValues { (name, field) -> if (name == "bodiesMax") field.text.toString().toIntOrNull() ?: JSONObject.NULL else number(field) }))
            .toString()
        run { application.submit(choices).getOrThrow() }
    }

    /** Takes no input while a job runs, but lets the user stop it. */
    private fun busy(running: Boolean) {
        form.forEach { it.isEnabled = !running }
        cancel.visibility = if (running) View.VISIBLE else View.GONE
    }

    /** Lets the application work, and shows how the job then stands, with a button for each thing that the user can do about it. */
    private fun run(work: () -> String) {
        save.isEnabled = false
        ways.removeAllViews()
        measuring.visibility = View.GONE
        shown.text = "Working."
        delivered.text = ""
        busy(true)
        thread {
            try {
                tellFreeMemory()
                val status = JSONObject(work())
                val completed = status.getString("state") == "completed"
                val said = status.getJSONArray("said")
                val offered = status.getJSONArray("ways")
                val lines = listOf(status.getString("state"), if (status.isNull("diagnostic")) null else status.getString("diagnostic")) + (0 until said.length()).map(said::getString)
                made = status.getString("format")
                if (completed) application.exportTo(written().path).getOrThrow()
                runOnUiThread {
                    busy(false)
                    shown.text = lines.filterNotNull().joinToString("\n")
                    save.isEnabled = completed
                    if (status.getBoolean("measurable")) showObject()
                    (0 until offered.length()).map(offered::getJSONObject).forEach { way ->
                        val action = way.getString("action")
                        ways.addView(button(way.getString("words")) {
                            if (!way.isNull("file")) {
                                val name = way.getString("file")
                                askWhereToSave(name) { File(cacheDir, name).also { application.save(action, it.path).getOrThrow() } }
                                return@button
                            }
                            run { application.take(action).getOrThrow() }
                        })
                    }
                }
            } catch (failure: Failure) {
                runOnUiThread {
                    busy(false)
                    shown.text = failure.reason()
                }
            } catch (error: IOException) {
                runOnUiThread {
                    busy(false)
                    shown.text = error.message
                }
            }
        }
    }
}
