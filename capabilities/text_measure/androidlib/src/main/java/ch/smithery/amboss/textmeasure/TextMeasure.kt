package ch.smithery.amboss.textmeasure

import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Typeface
import android.text.SpannableString
import android.text.Spanned
import android.text.StaticLayout
import android.text.TextPaint
import android.text.style.LeadingMarginSpan
import android.text.style.MetricAffectingSpan
import android.text.style.ReplacementSpan
import ch.smithery.amboss.AmbossFailure
import java.util.concurrent.ConcurrentHashMap
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.roundToInt

/** The typed failure `src/android.rs` reads: the font's name as its message. */
private const val UNKNOWN_FONT = 0

/**
 * Laid out this many times larger than asked: `StaticLayout` and its
 * margins work in whole pixels, a request in fractions of a point.
 */
private const val SCALE = 4f

/**
 * Where a styled text's lines break, behind `src/android.rs`: a
 * `StaticLayout` of the request's width, without the font's extra padding,
 * as a `TextView` lays out its text. The app registers its fonts by the
 * names its core asks for ([register]) before the first measure.
 */
object TextMeasure {
    private val fonts = ConcurrentHashMap<String, Typeface>()

    /** Makes `typeface` the font a request names `name`. */
    @JvmStatic
    fun register(name: String, typeface: Typeface) {
        fonts[name] = typeface
    }

    /** The line ends, as a JSON array, of the request (JSON, `src/text_measure.rs`). */
    @JvmStatic
    fun lineEnds(requestJson: String): String {
        val request = JSONObject(requestJson)
        val text = request.getString("text")
        val styled = SpannableString(text)
        val runs = request.getJSONArray("runs")
        for (index in 0 until runs.length()) {
            val run = runs.getJSONObject(index)
            val start = run.getInt("start")
            val end = start + run.getInt("length")
            styled.setSpan(span(run.getJSONObject("font")), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        }
        val indents = request.getJSONArray("indents")
        for (index in 0 until indents.length()) {
            val indent = indents.getJSONObject(index)
            val start = indent.getInt("start")
            val end = start + indent.getInt("length")
            val margin = LeadingMarginSpan.Standard(scaled(indent.getDouble("firstLine")), scaled(indent.getDouble("head")))
            styled.setSpan(margin, start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        }
        val paint = TextPaint(Paint.ANTI_ALIAS_FLAG or Paint.SUBPIXEL_TEXT_FLAG or Paint.LINEAR_TEXT_FLAG)
        apply(paint, request.getJSONObject("base"))
        val width = scaled(request.getDouble("width")).coerceAtLeast(1)
        val layout = StaticLayout.Builder.obtain(styled, 0, text.length, paint, width).setIncludePad(false).build()
        // The empty line a trailing newline starts is no line of the text.
        val ends = (0 until layout.lineCount).filter { layout.getLineStart(it) < layout.getLineEnd(it) }.map { layout.getLineEnd(it) }
        return JSONArray(ends).toString()
    }

    private fun scaled(points: Double): Int = (points * SCALE).roundToInt()

    private fun span(font: JSONObject): Any =
        if (font.getString("kind") == "hidden") HiddenSpan else FontSpan(typeface(font), font.getDouble("size").toFloat())

    private fun apply(paint: TextPaint, font: JSONObject) {
        if (font.getString("kind") == "hidden") {
            paint.textSize = 0f
        } else {
            paint.typeface = typeface(font)
            paint.textSize = font.getDouble("size").toFloat() * SCALE
        }
    }

    private fun typeface(font: JSONObject): Typeface =
        when (font.getString("kind")) {
            "monospace" -> Typeface.MONOSPACE
            else -> {
                val name = font.optString("name")
                fonts[name] ?: throw AmbossFailure(UNKNOWN_FONT, name)
            }
        }

    private class FontSpan(private val face: Typeface, private val size: Float) : MetricAffectingSpan() {
        override fun updateMeasureState(paint: TextPaint) = apply(paint)

        override fun updateDrawState(paint: TextPaint) = apply(paint)

        private fun apply(paint: TextPaint) {
            paint.typeface = face
            paint.textSize = size * SCALE
        }
    }

    /** A hidden mark: no width at all. */
    private object HiddenSpan : ReplacementSpan() {
        override fun getSize(paint: Paint, text: CharSequence?, start: Int, end: Int, fm: Paint.FontMetricsInt?): Int = 0

        override fun draw(
            canvas: Canvas, text: CharSequence?, start: Int, end: Int, x: Float, top: Int, y: Int, bottom: Int, paint: Paint,
        ) = Unit
    }
}
