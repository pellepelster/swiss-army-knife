package io.pelle.sak.notes

import android.content.Intent.ACTION_SEND
import android.content.Intent.ACTION_SEND_MULTIPLE
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SharedTest {
    @Test
    fun `a share is the photos of SEND or SEND_MULTIPLE with its text`() {
        assertEquals(Shared(listOf("a"), "caption"), shared(ACTION_SEND, "image/jpeg", listOf("a"), "caption"))
        assertEquals(Shared(listOf("a", "b"), ""), shared(ACTION_SEND_MULTIPLE, "image/*", listOf("a", null, "b"), null))
    }

    @Test
    fun `no share without a photo, of another type or another action`() {
        assertNull(shared(ACTION_SEND, "image/jpeg", listOf<String?>(null), "caption"))
        assertNull(shared(ACTION_SEND, "text/plain", listOf("a"), "caption"))
        assertNull(shared(ACTION_SEND, null, listOf("a"), null))
        assertNull(shared("android.intent.action.VIEW", "image/jpeg", listOf("a"), null))
    }

    private val own = setOf("io.pelle.sak.notes.photos", "io.pelle.sak.notes.androidx-startup")

    @Test
    fun `a content uri of another app is read`() {
        assertTrue(readable("content", "media", own))
        assertTrue(readable("content", "com.android.providers.media.documents", own))
    }

    @Test
    fun `a file, another scheme or a provider of this app is not read`() {
        assertFalse(readable("file", null, own))
        assertFalse(readable("file", "", own))
        assertFalse(readable("android.resource", "io.pelle.sak.notes", own))
        assertFalse(readable("content", "io.pelle.sak.notes.photos", own))
        assertFalse(readable("content", "0@io.pelle.sak.notes.photos", own))
        assertFalse(readable("content", "IO.pelle.sak.notes.PHOTOS", own))
        assertFalse(readable("content", "io.pelle.sak.notes.androidx-startup", own))
        assertFalse(readable("content", null, own))
        assertFalse(readable(null, "media", own))
    }
}
