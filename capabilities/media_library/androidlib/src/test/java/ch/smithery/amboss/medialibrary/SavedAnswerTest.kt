package ch.smithery.amboss.medialibrary

import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertThrows
import org.junit.Test

class SavedAnswerTest {
    /** `[0 u32][id string][reason string]`, as `decode_saved` reads it. */
    private fun unread(id: String, reason: String): ByteArray {
        val buffer = ByteArrayOutputStream()
        DataOutputStream(buffer).run {
            writeInt(0)
            for (text in listOf(id, reason)) {
                val bytes = text.toByteArray()
                writeInt(bytes.size)
                write(bytes)
            }
        }
        return buffer.toByteArray()
    }

    private val asset = byteArrayOf(0, 0, 0, 1, 7)

    private fun answer(
        publish: () -> Unit = {},
        takeBack: () -> Boolean = { error("a published photo is never taken back") },
        id: () -> String = { "42" },
        readBack: (String) -> ByteArray = { asset },
    ): ByteArray = answerSaved(publish, takeBack, id, readBack)

    // Scenario: the photo is written and published; its asset is the answer.
    @Test
    fun a_saved_photo_is_answered_as_its_asset() {
        assertArrayEquals(asset, answer(readBack = { id -> asset.also { assertEquals("42", id) } }))
    }

    // Scenario: the photo is published, and then something fails – its row's
    // uri holds no id, or its record cannot be written, even for want of
    // memory. The gallery has the photo: nothing is thrown, it is answered as
    // saved, with its id where there is one.
    @Test
    fun whatever_fails_after_the_publishing_is_no_failed_save() {
        assertArrayEquals(
            unread("", "java.lang.NumberFormatException: no id"),
            answer(id = { throw NumberFormatException("no id") }),
        )
        assertArrayEquals(
            unread("42", "java.io.IOException: no record"),
            answer(readBack = { throw java.io.IOException("no record") }),
        )
        assertArrayEquals(
            unread("42", "java.lang.OutOfMemoryError: full"),
            answer(readBack = { throw OutOfMemoryError("full") }),
        )
    }

    // Scenario: the publishing fails and the written row is taken back.
    // Nothing was saved: the failure is thrown as it is, the save may be
    // made again.
    @Test
    fun a_photo_not_published_and_taken_back_is_a_failed_save() {
        val refused = SecurityException("not yours")
        var readBack = false
        val thrown = assertThrows(SecurityException::class.java) {
            answer(
                publish = { throw refused },
                takeBack = { true },
                readBack = { readBack = true; asset },
            )
        }
        assertSame(refused, thrown)
        assertFalse(readBack)
    }

    // Scenario: the publishing fails – the media provider died in the call –
    // and the row is not taken back either. Nobody knows whether the gallery
    // shows the photo; saved again it could be there twice, so it is
    // answered as saved.
    @Test
    fun a_photo_neither_published_for_sure_nor_taken_back_counts_as_saved() {
        for (takeBack in listOf<() -> Boolean>({ false }, { throw IllegalStateException("dead") })) {
            assertArrayEquals(
                unread("42", "java.lang.IllegalStateException: provider died"),
                answer(
                    publish = { throw IllegalStateException("provider died") },
                    takeBack = takeBack,
                    readBack = { error("an unsure row is not read back") },
                ),
            )
        }
    }
}
