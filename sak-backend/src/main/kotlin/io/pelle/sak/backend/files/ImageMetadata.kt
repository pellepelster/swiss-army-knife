package io.pelle.sak.backend.files

import io.pelle.sak.api.storage.model.internal.BlobContent
import org.w3c.dom.Element
import java.io.BufferedInputStream
import java.io.EOFException
import java.io.IOException
import java.io.InputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import javax.imageio.ImageIO
import javax.imageio.ImageReader
import javax.imageio.metadata.IIOMetadata
import javax.imageio.stream.ImageInputStream
import javax.imageio.stream.MemoryCacheImageInputStream

// what the headers of the images the file storage takes tell, read without decoding the image
internal object ImageMetadata {
    // width and height, null when the image can not be read. Of a gif the extent of its logical screen and
    // of all its frames (SEC-51), null for one of more than MAX_GIF_FRAMES frames
    fun size(
        image: BlobContent,
        contentType: String,
    ): Pair<Int, Int>? =
        try {
            if (contentType == "image/webp") webpSize(image) else imageIoSize(image)
        } catch (_: IOException) {
            null
        }

    // in memory, ImageIO would cache in files of its own
    private fun imageIoSize(image: BlobContent): Pair<Int, Int>? =
        image.open().use { stream ->
            MemoryCacheImageInputStream(stream).use { input -> imageIoSize(input) }
        }

    private fun imageIoSize(input: ImageInputStream): Pair<Int, Int>? {
        val reader = ImageIO.getImageReaders(input).asSequence().firstOrNull() ?: return null
        try {
            reader.setInput(input, false, false)
            return if (reader.formatName.equals("gif", ignoreCase = true)) gifSize(reader) else reader.getWidth(0) to reader.getHeight(0)
        } finally {
            reader.dispose()
        }
    }

    // the most frames of a gif the storage takes. A frame read here is only its metadata, its data is skipped
    // and never decoded; the cap keeps the reads of a gif of many tiny frames (some 10 bytes each, so up to a
    // million in DEFAULT_MAX_SIZE) short. An animation of 1000 frames runs more than a minute at 15 frames a
    // second, more than a photo of an app or a gif of the web needs
    const val MAX_GIF_FRAMES = 1000

    // the largest extent of the logical screen and of each frame (its position plus its size): ImageIO tells
    // the size of frame 0 only, a client draws the logical screen and each frame. The frames are found one by one,
    // at most MAX_GIF_FRAMES + 1 of them, never all of a long gif (getNumImages(true) would read up to its end)
    private fun gifSize(reader: ImageReader): Pair<Int, Int>? {
        val screen = node(reader.streamMetadata ?: return null, GIF_STREAM, "LogicalScreenDescriptor") ?: return null
        var width = screen.int("logicalScreenWidth") ?: return null
        var height = screen.int("logicalScreenHeight") ?: return null
        var frame = 0
        while (true) {
            val metadata =
                try {
                    reader.getImageMetadata(frame)
                } catch (_: IndexOutOfBoundsException) {
                    break
                }
            if (++frame > MAX_GIF_FRAMES) return null
            val descriptor = node(metadata, GIF_IMAGE, "ImageDescriptor") ?: return null
            width = maxOf(width, (descriptor.int("imageLeftPosition") ?: return null) + (descriptor.int("imageWidth") ?: return null))
            height = maxOf(height, (descriptor.int("imageTopPosition") ?: return null) + (descriptor.int("imageHeight") ?: return null))
        }
        return if (frame == 0) null else width to height
    }

    private const val GIF_STREAM = "javax_imageio_gif_stream_1.0"
    private const val GIF_IMAGE = "javax_imageio_gif_image_1.0"

    private fun node(
        metadata: IIOMetadata,
        format: String,
        name: String,
    ): Element? {
        val children = (metadata.getAsTree(format) as Element).getElementsByTagName(name)
        return if (children.length == 0) null else children.item(0) as Element
    }

    private fun Element.int(name: String): Int? = getAttribute(name).toIntOrNull()

    // the canvas of an extended webp, or the frame of a lossy or lossless one
    private fun webpSize(image: BlobContent): Pair<Int, Int>? {
        val head = image.open().use { it.readNBytes(30) }
        if (head.size < 30) return null
        val bytes = ByteBuffer.wrap(head).order(ByteOrder.LITTLE_ENDIAN)
        fun uint24(offset: Int) = (head[offset].toInt() and 0xFF) or ((head[offset + 1].toInt() and 0xFF) shl 8) or ((head[offset + 2].toInt() and 0xFF) shl 16)
        return when (String(head, 12, 4, Charsets.US_ASCII)) {
            "VP8X" -> uint24(24) + 1 to uint24(27) + 1
            "VP8 " -> (bytes.getShort(26).toInt() and 0x3FFF) to (bytes.getShort(28).toInt() and 0x3FFF)
            "VP8L" -> {
                val bits = bytes.getInt(21)
                (bits and 0x3FFF) + 1 to ((bits ushr 14) and 0x3FFF) + 1
            }
            else -> null
        }
    }

    // the scans of a jpeg, at most limit + 1: a baseline jpeg has one, a progressive one some ten. Each
    // scan is a pass of the decoder over the whole image, so a jpeg of many small scans takes long to
    // decode (SEC-50). Null when its markers can not be read
    fun jpegScans(
        image: BlobContent,
        limit: Int,
    ): Int? =
        try {
            image.open().use { jpegScans(BufferedInputStream(it), limit) }
        } catch (_: IOException) {
            null
        }

    private fun jpegScans(
        input: InputStream,
        limit: Int,
    ): Int? {
        fun next(): Int = input.read().also { if (it < 0) throw EOFException() }
        if (next() != 0xFF || next() != 0xD8) return null
        var scans = 0
        // the marker read at the end of the entropy coded data of a scan
        var pending: Int? = null
        while (true) {
            val marker =
                pending ?: run {
                    if (next() != 0xFF) return null
                    var byte = next()
                    // fill bytes
                    while (byte == 0xFF) byte = next()
                    byte
                }
            pending = null
            when (marker) {
                // the end of the image
                0xD9 -> return scans
                // markers without a length
                0x01, in 0xD0..0xD7 -> continue
            }
            val length = (next() shl 8) or next()
            if (length < 2) return null
            input.skipNBytes((length - 2).toLong())
            if (marker != 0xDA) continue
            if (++scans > limit) return scans
            // the entropy coded data: a 0xFF is a stuffed zero, a restart or the next marker
            while (pending == null) {
                if (next() != 0xFF) continue
                var byte = next()
                while (byte == 0xFF) byte = next()
                if (byte != 0x00 && byte !in 0xD0..0xD7) pending = byte
            }
        }
    }
}
