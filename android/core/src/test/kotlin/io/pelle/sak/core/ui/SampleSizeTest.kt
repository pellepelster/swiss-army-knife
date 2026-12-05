package io.pelle.sak.core.ui

import org.junit.Assert.assertEquals
import org.junit.Test

class SampleSizeTest {
    @Test
    fun `an image of at most the size is decoded whole`() {
        assertEquals(1, sampleSize(2048, 1536, 2048))
        assertEquals(1, sampleSize(1, 1, 2048))
        assertEquals(1, sampleSize(1536, 2048, 2048))
    }

    @Test
    fun `a larger image is decoded at the smallest power of two that fits its longer side`() {
        assertEquals(2, sampleSize(2049, 10, 2048))
        assertEquals(2, sampleSize(10, 4096, 2048))
        // 4097 / 2 rounded up is 2049
        assertEquals(4, sampleSize(4097, 4097, 2048))
        // the logical screen of a gif at most
        assertEquals(32, sampleSize(65535, 65535, 2048))
        assertEquals(1 shl 20, sampleSize(Int.MAX_VALUE, 1, 2048))
    }

    @Test
    fun `an image whose size is not known is decoded as it is`() {
        assertEquals(1, sampleSize(0, 0, 2048))
        assertEquals(1, sampleSize(-1, 100, 2048))
    }
}
