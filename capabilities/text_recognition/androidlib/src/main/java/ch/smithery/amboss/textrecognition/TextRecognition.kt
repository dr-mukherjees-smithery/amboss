package ch.smithery.amboss.textrecognition

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import ch.smithery.amboss.AmbossFailure
import com.google.android.gms.tasks.Tasks
import com.google.mlkit.common.model.DownloadConditions
import com.google.mlkit.common.model.RemoteModelManager
import com.google.mlkit.vision.digitalink.recognition.DigitalInkRecognition
import com.google.mlkit.vision.digitalink.recognition.DigitalInkRecognitionModel
import com.google.mlkit.vision.digitalink.recognition.DigitalInkRecognitionModelIdentifier
import com.google.mlkit.vision.digitalink.recognition.DigitalInkRecognizerOptions
import com.google.mlkit.vision.digitalink.recognition.Ink
import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale

/**
 * The handwriting model for a language (ML Kit Digital Ink): the first tag
 * Digital Ink knows, else that tag without its region, else English.
 * Downloaded once; then recognition runs on the device, offline. The app
 * downloads it before the first reading (a reading without it is
 * unavailable).
 */
object HandwritingModel {
    private val manager = RemoteModelManager.getInstance()

    @JvmStatic
    fun forLanguages(tags: List<String>): DigitalInkRecognitionModel {
        val identifier = (tags + tags.map { it.substringBefore('-') } + "en-US").firstNotNullOfOrNull { tag ->
            runCatching { DigitalInkRecognitionModelIdentifier.fromLanguageTag(tag) }.getOrNull()
        } ?: DigitalInkRecognitionModelIdentifier.EN_US
        return DigitalInkRecognitionModel.builder(identifier).build()
    }

    @JvmStatic
    fun forDevice(): DigitalInkRecognitionModel = forLanguages(listOf(Locale.getDefault().toLanguageTag()))

    /** Blocks: call off the main thread. */
    @JvmStatic
    fun isDownloaded(model: DigitalInkRecognitionModel): Boolean = Tasks.await(manager.isModelDownloaded(model))

    /** Blocks until the model is on the device; fails without a network. */
    @JvmStatic
    fun download(model: DigitalInkRecognitionModel) {
        Tasks.await(manager.download(model, DownloadConditions.Builder().build()))
    }

    @JvmStatic
    fun online(context: Context): Boolean {
        val connectivity = context.getSystemService(ConnectivityManager::class.java) ?: return false
        val capabilities = connectivity.getNetworkCapabilities(connectivity.activeNetwork) ?: return false
        return capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
    }
}

/**
 * Handwriting read as text with ML Kit Digital Ink, called from Rust
 * (`text_recognition/src/android.rs`) on the core's threads: it waits for
 * ML Kit's answer. The strokes come as JSON (`[{"points":[{"x","y","t_ms",
 * "width"}]}]`), the lines go back as JSON (`[{"text","confidence","box":
 * {"x","y","width","height"}}]`). One line comes back: the best candidate,
 * its box around all strokes.
 */
object TextRecognition {
    /** The typed failure the contract calls unavailable. */
    private const val UNAVAILABLE = 0

    @JvmStatic
    fun recognize(strokesJson: String, languagesJson: String): String {
        val languages = JSONArray(languagesJson).let { tags -> (0 until tags.length()).map { tags.getString(it) } }
        val strokes = JSONArray(strokesJson).let { all ->
            (0 until all.length()).map { index ->
                val points = all.getJSONObject(index).getJSONArray("points")
                (0 until points.length()).map { points.getJSONObject(it) }
            }
        }.filter { it.isNotEmpty() }
        if (strokes.isEmpty()) return "[]"
        val model = HandwritingModel.forLanguages(languages)
        if (!runCatching { HandwritingModel.isDownloaded(model) }.getOrDefault(false)) {
            throw AmbossFailure(UNAVAILABLE, "the handwriting model is not downloaded")
        }
        val ink = Ink.builder().apply {
            strokes.forEach { points ->
                addStroke(
                    Ink.Stroke.builder().apply {
                        points.forEach {
                            addPoint(Ink.Point.create(it.getDouble("x").toFloat(), it.getDouble("y").toFloat(), it.getLong("t_ms")))
                        }
                    }.build(),
                )
            }
        }.build()
        val recognizer = DigitalInkRecognition.getClient(DigitalInkRecognizerOptions.builder(model).build())
        try {
            val result = Tasks.await(recognizer.recognize(ink))
            val best = result.candidates.firstOrNull() ?: return "[]"
            val xs = strokes.flatten().map { it.getDouble("x") }
            val ys = strokes.flatten().map { it.getDouble("y") }
            val box = JSONObject()
                .put("x", xs.min())
                .put("y", ys.min())
                .put("width", xs.max() - xs.min())
                .put("height", ys.max() - ys.min())
            val line = JSONObject()
                .put("text", best.text)
                .put("confidence", best.score?.let { 1.0 / (1.0 + it) } ?: 1.0)
                .put("box", box)
            return JSONArray().put(line).toString()
        } finally {
            recognizer.close()
        }
    }
}
