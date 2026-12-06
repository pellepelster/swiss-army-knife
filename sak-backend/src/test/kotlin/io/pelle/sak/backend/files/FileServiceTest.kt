package io.pelle.sak.backend.files

import io.pelle.sak.storage.FilesystemLocalStorage
import io.pelle.sak.storage.WriteGuard
import io.kotest.assertions.throwables.shouldThrow
import io.kotest.matchers.ints.shouldBeGreaterThan
import io.kotest.matchers.shouldBe
import io.kotest.matchers.shouldNotBe
import io.kotest.matchers.types.shouldBeInstanceOf
import io.pelle.sak.model.SakDatabase
import io.pelle.sak.model.files.StoredFile
import io.pelle.sak.api.storage.model.internal.BlobContent
import io.pelle.sak.api.storage.model.internal.BlobPath
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.awt.Color
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.file.Files
import java.nio.file.Path
import javax.imageio.ImageIO
import javax.sound.sampled.UnsupportedAudioFileException
import io.pelle.sak.model.testing.Media
import io.pelle.sak.api.testing.testClock

class FileServiceTest {
    @TempDir
    lateinit var tempDir: Path

    private val clock = testClock()

    private val database by lazy { SakDatabase.open(tempDir.resolve("sak.db")) }

    private val dir by lazy { tempDir.resolve("files") }

    private val service by lazy { FileService(database, dir, clock, maxSize = 1024) }

    // where the storage keeps a file on disk: below its resource id (MODEL-8)
    private fun stored(file: StoredFile, name: String = "content") = dir.resolve(file.resourceId.value).resolve(name)

    @Test
    fun `stores a file with its type, size and uploader, its content below its resource id`() {
        val content = Media.JPEG + "a photo".toByteArray()

        val file = service.store(content.inputStream(), "pelle@pelle.io").shouldBeInstanceOf<FileStoreResult.Stored>().file
        file shouldBe StoredFile(file.id, file.resourceId, "image/jpeg", content.size.toLong(), "pelle@pelle.io", clock.instant(), null)
        Files.readAllBytes(stored(file)) shouldBe content
        service.content(file)!!.let { it.size shouldBe content.size.toLong(); it.open().use { stream -> stream.readAllBytes() } shouldBe content }
        service.byId("pelle@pelle.io", file.id) shouldBe file
        service.byIds("pelle@pelle.io", listOf(file.id, 4711)) shouldBe mapOf(file.id to file)
        // only to the address that uploaded it
        service.byId("other@example.org", file.id) shouldBe null
        service.byIds("other@example.org", listOf(file.id)) shouldBe emptyMap()
    }

    @Test
    fun `a discovered text is kept to MAX_DISCOVERED_LENGTH, never between the halves of a character (SEC-20)`() {
        discoveredOf("short") shouldBe "short"
        discoveredOf("a".repeat(MAX_DISCOVERED_LENGTH + 10)).length shouldBe MAX_DISCOVERED_LENGTH
        // an emoji of two chars across the limit goes whole
        val across = "a".repeat(MAX_DISCOVERED_LENGTH - 1) + "😀" + "b"
        discoveredOf(across) shouldBe "a".repeat(MAX_DISCOVERED_LENGTH - 1)
    }

    @Test
    fun `every upload is a file of its own, also of the same content`() {
        val content = Media.PNG + "same".toByteArray()
        val first = (service.store(content.inputStream(), "pelle@pelle.io") as FileStoreResult.Stored).file
        val second = (service.store(content.inputStream(), "other@example.org") as FileStoreResult.Stored).file
        service.byId("pelle@pelle.io", second.id) shouldBe null
        service.byId("other@example.org", second.id) shouldBe second

        second.id shouldNotBe first.id
        second.owner shouldBe "other@example.org"
        second.resourceId shouldNotBe first.resourceId
        Files.readAllBytes(stored(second)) shouldBe content
        // the uploads went, nothing but the two files and the empty staging directory stay
        Files.list(dir).use { it.toList() }.map { it.fileName.toString() }.toSet() shouldBe
            setOf(first.resourceId.value, second.resourceId.value, FilesystemLocalStorage.STAGING_DIRECTORY)
        Files.list(dir.resolve(FilesystemLocalStorage.STAGING_DIRECTORY)).use { it.count() } shouldBe 0
    }

    @Test
    fun `takes images only, told by their first bytes, and nothing larger than the limit`() {
        service.store("<html>".toByteArray().inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.UNSUPPORTED_TYPE
        service.store(ByteArray(0).inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.UNSUPPORTED_TYPE
        service.store((Media.JPEG + ByteArray(1024)).inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.TooLarge
        service.store(Media.image(4, 3, "gif").inputStream(), "pelle@pelle.io").shouldBeInstanceOf<FileStoreResult.Stored>()
            .file.contentType shouldBe "image/gif"
        service.store(Media.webp(4, 3).inputStream(), "pelle@pelle.io")
            .shouldBeInstanceOf<FileStoreResult.Stored>().file.contentType shouldBe "image/webp"
        // the first bytes of an image are not enough, it has to be one
        service.store(("GIF89a" + "x").toByteArray().inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.UNSUPPORTED_TYPE
        service.store(Media.JPEG.copyOf(4).inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.UNSUPPORTED_TYPE
        service.store("RIFF\u0000\u0000\u0000\u0000WAVEfmt ".toByteArray().inputStream(), "pelle@pelle.io") shouldBe
            FileStoreResult.UNSUPPORTED_TYPE
        // nothing stays behind of the rejected ones
        Files.list(dir).use { it.toList() }.none { it.fileName.toString().startsWith("upload-") } shouldBe true
        service.byId("pelle@pelle.io", 4711) shouldBe null
    }


    @Test
    fun `makes a thumbnail of an image when it is first asked for and keeps it`() {
        val file = (service(maxSize = 10_000_000).store(Media.image(2048, 1365, "jpg").inputStream(), "pelle@pelle.io") as FileStoreResult.Stored).file

        val thumbnail = stored(file, "thumbnail-480.jpg")
        service(maxSize = 10_000_000).thumbnail(file)!!.open().use { ImageIO.read(it) }.let {
            it.width shouldBe 480
            it.height shouldBe 319
            Color(it.getRGB(240, 160)).let { pixel -> (pixel.red > 200 && pixel.blue < 80) shouldBe true }
        }
        val modified = Files.getLastModifiedTime(thumbnail)
        service.thumbnail(file)!!.size shouldBe Files.size(thumbnail)
        Files.getLastModifiedTime(thumbnail) shouldBe modified
    }

    @Test
    fun `small images keep their size, transparent ones get a white background`() {
        val file = (service(maxSize = 10_000_000).store(Media.image(200, 100, "png").inputStream(), "pelle@pelle.io") as FileStoreResult.Stored).file
        service.thumbnail(file)!!.open().use { ImageIO.read(it) }.let {
            it.width shouldBe 200
            it.height shouldBe 100
        }
    }

    @Test
    fun `an image that can not be read has no thumbnail, it is not read again`() {
        val file = (service.store(Media.JPEG.inputStream(), "pelle@pelle.io") as FileStoreResult.Stored).file
        val content = Files.readAllBytes(stored(file))
        Files.write(stored(file), Media.JPEG.copyOf(4))
        service.thumbnail(file) shouldBe null

        // readable again, the marker keeps it from being decoded
        Files.write(stored(file), content)
        service.thumbnail(file) shouldBe null
    }

    @Test
    fun `makes the thumbnail of a content once when it is asked for many times at once`() {
        val file = (service(maxSize = 10_000_000).store(Media.image(2048, 1365, "jpg").inputStream(), "pelle@pelle.io") as FileStoreResult.Stored).file
        val start = java.util.concurrent.CountDownLatch(1)
        val asked = FileService.MAX_WAITING_DECODES
        val pool = java.util.concurrent.Executors.newFixedThreadPool(asked)
        try {
            val thumbnails = (1..asked).map { pool.submit<Long?> { start.await(); service.thumbnail(file)?.size } }
            start.countDown()
            thumbnails.map { it.get(30, java.util.concurrent.TimeUnit.SECONDS) }.toSet() shouldBe setOf(Files.size(stored(file, "thumbnail-480.jpg")))
        } finally {
            pool.shutdownNow()
        }
        // nothing is left staged
        Files.list(dir.resolve(FilesystemLocalStorage.STAGING_DIRECTORY)).use { it.count() } shouldBe 0
    }

    @Test
    fun `refuses a thumbnail to make at once while MAX_WAITING_DECODES are made or waited for, a made one not (SEC-50)`() {
        val real = FilesystemLocalStorage(dir)
        val reading = java.util.concurrent.CountDownLatch(1)
        val release = java.util.concurrent.CountDownLatch(1)
        // the content of a file is read by a decode only once it is stored; the decode waits here
        var hold = false
        val storage =
            object : io.pelle.sak.api.storage.LocalStorage by real {
                override fun content(path: BlobPath): BlobContent? {
                    if (hold && path.segments.last() == "content") {
                        reading.countDown()
                        release.await()
                    }
                    return real.content(path)
                }
            }
        val files = FileService(database, storage, clock, maxSize = 10_000_000)
        val made = (files.store(Media.image(600, 400, "png").inputStream(), "pelle@pelle.io") as FileStoreResult.Stored).file
        files.thumbnail(made).shouldNotBe(null)
        val file = (files.store(Media.image(600, 400, "png").inputStream(), "pelle@pelle.io") as FileStoreResult.Stored).file
        hold = true

        val pool = java.util.concurrent.Executors.newFixedThreadPool(FileService.MAX_WAITING_DECODES)
        try {
            // one decodes, the others wait for its lock: all hold a place
            val first = pool.submit<BlobContent?> { files.thumbnail(file) }
            reading.await(10, java.util.concurrent.TimeUnit.SECONDS) shouldBe true
            val others = (2..FileService.MAX_WAITING_DECODES).map { pool.submit<BlobContent?> { files.thumbnail(file) } }
            val waiting = files.javaClass.getDeclaredField("waiting").apply { isAccessible = true }.get(files) as java.util.concurrent.Semaphore
            val deadline = System.nanoTime() + 10_000_000_000
            while (waiting.availablePermits() > 0 && System.nanoTime() < deadline) Thread.onSpinWait()
            waiting.availablePermits() shouldBe 0

            shouldThrow<FileService.DecodesBusyException> { files.thumbnail(file) }
            // a made thumbnail needs no decode
            files.thumbnail(made).shouldNotBe(null)

            release.countDown()
            (listOf(first) + others).map { it.get(30, java.util.concurrent.TimeUnit.SECONDS)?.size }.toSet() shouldBe
                setOf(Files.size(stored(file, "thumbnail-480.jpg")))
            waiting.availablePermits() shouldBe FileService.MAX_WAITING_DECODES
        } finally {
            release.countDown()
            pool.shutdownNow()
        }
    }

    @Test
    fun `takes a jpeg of at most MAX_JPEG_SCANS scans, a progressive one of an encoder too (SEC-50)`() {
        val large = service(maxSize = 10_000_000)
        large.store(progressiveJpeg().inputStream(), "pelle@pelle.io").shouldBeInstanceOf<FileStoreResult.Stored>()
        large.store(jpegOfScans(FileService.MAX_JPEG_SCANS).inputStream(), "pelle@pelle.io").shouldBeInstanceOf<FileStoreResult.Stored>()
        large.store(jpegOfScans(FileService.MAX_JPEG_SCANS + 1).inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.UNSUPPORTED_TYPE
        // no end of the image: its markers can not be read
        val baseline = Media.image(64, 48, "jpg")
        large.store(baseline.copyOf(baseline.size - 2).inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.UNSUPPORTED_TYPE
    }

    private fun progressiveJpeg(): ByteArray {
        val image = java.awt.image.BufferedImage(640, 480, java.awt.image.BufferedImage.TYPE_INT_RGB)
        val writer = ImageIO.getImageWritersByFormatName("jpg").next()
        val out = java.io.ByteArrayOutputStream()
        ImageIO.createImageOutputStream(out).use { stream ->
            writer.output = stream
            val param = writer.defaultWriteParam.apply { progressiveMode = javax.imageio.ImageWriteParam.MODE_DEFAULT }
            writer.write(null, javax.imageio.IIOImage(image, null, null), param)
            writer.dispose()
        }
        val bytes = out.toByteArray()
        // more than one scan, as a progressive jpeg has
        (bytes.toList().windowed(2).count { (a, b) -> a == 0xFF.toByte() && b == 0xDA.toByte() } > 1) shouldBe true
        return bytes
    }

    // a baseline jpeg whose one scan, its header and its data, is there count times
    private fun jpegOfScans(count: Int): ByteArray {
        val bytes = Media.image(64, 48, "jpg")
        val scan = bytes.toList().windowed(2).indexOfFirst { (a, b) -> a == 0xFF.toByte() && b == 0xDA.toByte() }
        val end = bytes.size - 2
        val head = bytes.copyOfRange(0, scan)
        val one = bytes.copyOfRange(scan, end)
        return head + (1..count).fold(ByteArray(0)) { all, _ -> all + one } + bytes.copyOfRange(end, bytes.size)
    }

    @Test
    fun `takes images of at most 2048 pixels on their longer side, as the apps scale them`() {
        val large = service(maxSize = 10_000_000)
        large.store(Media.image(2048, 10, "png").inputStream(), "pelle@pelle.io").shouldBeInstanceOf<FileStoreResult.Stored>()
        large.store(Media.image(10, 2049, "png").inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.IMAGE_TOO_LARGE
        large.store(Media.image(2049, 10, "jpg").inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.IMAGE_TOO_LARGE
        large.store(Media.webp(2049, 10).inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.IMAGE_TOO_LARGE
    }

    @Test
    fun `takes a gif only when its logical screen and every frame fit into 2048 pixels (SEC-51)`() {
        val large = service(maxSize = 10_000_000)
        large.store(gif(20, 10, Frame(0, 0, 20, 10), Frame(5, 2, 10, 8), Frame(0, 0, 20, 10)).inputStream(), "pelle@pelle.io")
            .shouldBeInstanceOf<FileStoreResult.Stored>().file.contentType shouldBe "image/gif"
        large.store(gif(2048, 2048, Frame(0, 0, 4, 4), Frame(2044, 2044, 4, 4)).inputStream(), "pelle@pelle.io")
            .shouldBeInstanceOf<FileStoreResult.Stored>()
        // ImageIO tells the size of frame 0 only
        large.store(gif(65535, 65535, Frame(0, 0, 4, 4)).inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.IMAGE_TOO_LARGE
        large.store(gif(4, 4, Frame(0, 0, 4, 4), Frame(0, 0, 3000, 4)).inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.IMAGE_TOO_LARGE
        large.store(gif(4, 4, Frame(0, 0, 4, 4), Frame(0, 2046, 4, 4)).inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.IMAGE_TOO_LARGE
    }

    @Test
    fun `takes a gif of at most MAX_GIF_FRAMES frames`() {
        val large = service(maxSize = 10_000_000)
        val frame = Frame(0, 0, 4, 4)
        large.store(gif(4, 4, *Array(ImageMetadata.MAX_GIF_FRAMES) { frame }).inputStream(), "pelle@pelle.io")
            .shouldBeInstanceOf<FileStoreResult.Stored>()
        large.store(gif(4, 4, *Array(ImageMetadata.MAX_GIF_FRAMES + 1) { frame }).inputStream(), "pelle@pelle.io") shouldBe
            FileStoreResult.UNSUPPORTED_TYPE
    }

    @Test
    fun `takes an animated gif of the gif writer of ImageIO`() {
        val writer = ImageIO.getImageWritersByFormatName("gif").next()
        val bytes = java.io.ByteArrayOutputStream()
        ImageIO.createImageOutputStream(bytes).use { output ->
            writer.output = output
            writer.prepareWriteSequence(null)
            listOf(Color.ORANGE, Color.BLUE).forEach { color ->
                val image = java.awt.image.BufferedImage(30, 20, java.awt.image.BufferedImage.TYPE_INT_RGB)
                image.createGraphics().apply {
                    this.color = color
                    fillRect(0, 0, 30, 20)
                    dispose()
                }
                writer.writeToSequence(javax.imageio.IIOImage(image, null, null), null)
            }
            writer.endWriteSequence()
        }
        writer.dispose()
        service(maxSize = 10_000_000).store(bytes.toByteArray().inputStream(), "pelle@pelle.io").shouldBeInstanceOf<FileStoreResult.Stored>()
    }

    private class Frame(
        val left: Int,
        val top: Int,
        val width: Int,
        val height: Int,
    )

    // a gif89a of the logical screen and the frames, each of one pixel of data: the storage reads only the
    // descriptors, never the data
    private fun gif(
        width: Int,
        height: Int,
        vararg frames: Frame,
    ): ByteArray {
        val out = java.io.ByteArrayOutputStream()
        fun short(value: Int) = out.write(byteArrayOf(value.toByte(), (value shr 8).toByte()))
        out.write("GIF89a".toByteArray())
        short(width)
        short(height)
        // a global color table of two colors
        out.write(byteArrayOf(0x80.toByte(), 0, 0, 0, 0, 0, -1, -1, -1))
        frames.forEach { frame ->
            out.write(0x2C)
            short(frame.left)
            short(frame.top)
            short(frame.width)
            short(frame.height)
            out.write(0)
            // lzw of code size 2: clear, pixel 0, end
            out.write(byteArrayOf(2, 2, 0x44, 0x01, 0))
        }
        out.write(0x3B)
        return out.toByteArray()
    }

    @Test
    fun `can not tell the length of a recording whose header leaves its frames open`() {
        val pcm = javax.sound.sampled.AudioFormat(16_000f, 16, 1, true, false)
        val unknownRate = javax.sound.sampled.AudioFormat(javax.sound.sampled.AudioFormat.Encoding.PCM_SIGNED, -1f, 16, 1, 2, -1f, false)
        fun format(
            audio: javax.sound.sampled.AudioFormat,
            frames: Int,
        ) = javax.sound.sampled.AudioFileFormat(javax.sound.sampled.AudioFileFormat.Type.WAVE, audio, frames)

        Recordings.recordingSeconds(format(pcm, 32_000)) shouldBe 2f
        Recordings.recordingSeconds(format(pcm, javax.sound.sampled.AudioSystem.NOT_SPECIFIED)) shouldBe null
        Recordings.recordingSeconds(format(unknownRate, 32_000)) shouldBe null
    }

    @Test
    fun `takes recordings of at most five minutes, as the apps record them`() {
        val recordings = service(maxSize = 10_000_000)
        recordings.store(Media.wav(seconds = 300, rate = 100f).inputStream(), "pelle@pelle.io").shouldBeInstanceOf<FileStoreResult.Stored>()
        recordings.store(Media.wav(seconds = 301, rate = 100f).inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.RECORDING_TOO_LONG
    }

    // the uploader writes the header: a frame of 32767 channels made the waveform block read 1 GB
    @Test
    fun `takes no recording but mono or stereo pcm of 8 or 16 bit`() {
        val recordings = service(maxSize = 10_000_000)
        recordings.store(wavHeader(channels = 32767).inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.UNSUPPORTED_TYPE
        recordings.store(wavHeader(channels = 3).inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.UNSUPPORTED_TYPE
        recordings.store(wavHeader(channels = 1, bits = 24).inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.UNSUPPORTED_TYPE
        recordings.store(wavHeader(channels = 2).inputStream(), "pelle@pelle.io").shouldBeInstanceOf<FileStoreResult.Stored>()
        recordings.store(wavHeader(channels = 1, bits = 8).inputStream(), "pelle@pelle.io").shouldBeInstanceOf<FileStoreResult.Stored>()
    }

    @Test
    fun `draws no waveform of a recording of many channels, stored before they were refused`() {
        val header = wavHeader(channels = 32767)
        shouldThrow<UnsupportedAudioFileException> {
            Recordings.waveform(BlobContent(header.size.toLong()) { header.inputStream() })
        }
    }

    // a wav of pcm at 16 kHz without samples
    private fun wavHeader(
        channels: Int,
        bits: Int = 16,
    ): ByteArray {
        val frameSize = channels * bits / 8
        return ByteBuffer
            .allocate(44)
            .order(ByteOrder.LITTLE_ENDIAN)
            .put("RIFF".toByteArray())
            .putInt(36)
            .put("WAVE".toByteArray())
            .put("fmt ".toByteArray())
            .putInt(16)
            .putShort(1)
            .putShort(channels.toShort())
            .putInt(16_000)
            .putInt(16_000 * frameSize)
            .putShort(frameSize.toShort())
            .putShort(bits.toShort())
            .put("data".toByteArray())
            .putInt(0)
            .array()
    }

    @Test
    fun `stores wav recordings, their thumbnail is their waveform`() {
        val file =
            (service(maxSize = 10_000_000).store(Media.wav(seconds = 2).inputStream(), "pelle@pelle.io") as FileStoreResult.Stored).file
        file.contentType shouldBe "audio/wav"

        service.thumbnail(file)!!.open().use { ImageIO.read(it) }.let {
            it.width shouldBe 480
            it.height shouldBe 360
            // the loud second half has higher bars than the quiet first half
            fun inked(x: Int) = (0 until it.height).count { y -> Color(it.getRGB(x, y)).red < 128 }
            inked(it.width * 3 / 4) shouldBeGreaterThan inked(it.width / 4)
        }
    }

    @Test
    fun `reads large images with fewer pixels, at least four times the size`() {
        Thumbnails.subsampling(2048, 128) shouldBe 4
        Thumbnails.subsampling(2048, 256) shouldBe 2
        Thumbnails.subsampling(2048, 480) shouldBe 1
        Thumbnails.subsampling(100, 128) shouldBe 1

        val file = (service(maxSize = 10_000_000).store(Media.image(2048, 1365, "jpg").inputStream(), "pelle@pelle.io") as FileStoreResult.Stored).file
        Thumbnails.decode(service.content(file)!!, 128)!!.width shouldBe 512
        service.thumbnail(file, 128)!!.open().use { ImageIO.read(it) }.let {
            it.width shouldBe 128
            it.height shouldBe 85
            Color(it.getRGB(64, 42)).let { pixel -> (pixel.red > 200 && pixel.blue < 80) shouldBe true }
        }
    }

    private fun service(maxSize: Long) = FileService(database, dir, clock, maxSize)


    @Test
    fun `no file is stored when the data volume has no room`() {
        var free = 0L
        val guarded = FileService(database, dir, clock, guard = WriteGuard({ free }, minFreeBytes = 1))

        guarded.store(Media.JPEG.inputStream(), "pelle@pelle.io") shouldBe FileStoreResult.NoRoom

        free = 1
        guarded.store(Media.JPEG.inputStream(), "pelle@pelle.io").shouldBeInstanceOf<FileStoreResult.Stored>()
    }
}
