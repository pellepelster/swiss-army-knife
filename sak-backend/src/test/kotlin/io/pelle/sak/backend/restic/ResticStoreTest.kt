package io.pelle.sak.backend.restic

import io.kotest.matchers.shouldBe
import io.pelle.sak.model.ResourceId
import io.pelle.sak.storage.FilesystemLocalStorage
import io.pelle.sak.storage.LocalBlobStore
import io.pelle.sak.storage.WriteGuard
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.Path
import java.security.MessageDigest
import java.util.HexFormat
import java.util.concurrent.CyclicBarrier
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

// the store with two storages and a switch between them, as the data volume and the bucket of the S3
// storage are; ResticRestTest has the store on the data volume through the REST protocol
class ResticStoreTest {
    @TempDir
    lateinit var tempDir: Path

    private fun storage(name: String): ResticFileStorage {
        val volume = BlobResticFileStorage(LocalBlobStore(FilesystemLocalStorage(Files.createDirectories(tempDir.resolve(name))), WriteGuard({ Long.MAX_VALUE }, minFreeBytes = 0)))
        return object : ResticFileStorage by volume {
            override val place = name
        }
    }

    private val volume by lazy { storage("volume") }

    private val bucket by lazy { storage("bucket") }

    // the switch of the settings
    private var s3 = false

    private val store by lazy { ResticStore { if (s3) bucket else volume } }

    private val repository = ResourceId.of("abcdefghijkl")!!

    private fun file(content: String) = ResticFile("data", HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(content.toByteArray())))

    private fun save(content: String) = store.save(repository, file(content), content.byteInputStream())

    private fun names(): List<String> = mutableListOf<String>().also { names -> store.forEach(repository, "data") { name, _ -> names.add(name) } }

    @Test
    fun `a repository is read and written where the switch points to, its files are not moved`() {
        save("on the volume") shouldBe ResticFileSaveResult.Saved
        store.save(repository, ResticFile.config, "the config".byteInputStream()) shouldBe ResticFileSaveResult.NotEmpty
        store.exists(repository) shouldBe true
        store.usage(repository) shouldBe 13

        s3 = true
        // nothing of it is in the bucket
        store.exists(repository) shouldBe false
        store.size(repository, file("on the volume")) shouldBe null
        store.usage(repository) shouldBe 0
        names() shouldBe emptyList()
        store.delete(repository, file("on the volume")) shouldBe false
        // the same repository starts again there
        store.save(repository, ResticFile.config, "the config".byteInputStream()) shouldBe ResticFileSaveResult.Saved
        save("in the bucket") shouldBe ResticFileSaveResult.Saved
        save("in the bucket, too") shouldBe ResticFileSaveResult.Saved
        save("in the bucket") shouldBe ResticFileSaveResult.Repeated
        store.usage(repository) shouldBe 10 + 13 + 18
        names().size shouldBe 2

        s3 = false
        // what was on the volume is there as it was, with its own count
        names() shouldBe listOf(file("on the volume").name)
        store.usage(repository) shouldBe 13
        store.open(repository, file("on the volume"), 0, 13, 13)!!.use { it.readAllBytes().decodeToString() } shouldBe "on the volume"
        store.delete(repository, file("on the volume")) shouldBe true
        store.usage(repository) shouldBe 0

        s3 = true
        store.usage(repository) shouldBe 10 + 13 + 18
    }

    @Test
    fun `a file named by its hash sent again is not written again, one of another size there is not replaced in either storage (BK-20)`() {
        listOf(false, true).forEach {
            s3 = it
            val storage = if (s3) bucket else volume
            save("sent twice") shouldBe ResticFileSaveResult.Saved
            save("sent twice") shouldBe ResticFileSaveResult.Repeated
            store.usage(repository) shouldBe 10
            // a file the store did not write, of another size than its content
            storage.stage(repository, file("damaged"), "other".byteInputStream(), null, 100)!!.commit()
            save("damaged") shouldBe ResticFileSaveResult.Exists
            store.open(repository, file("damaged"), 0, 5, 5)!!.use { it.readAllBytes().decodeToString() } shouldBe "other"
            store.save(repository, ResticFile.config, "the config".byteInputStream()) shouldBe ResticFileSaveResult.NotEmpty
        }
    }

    @Test
    fun `of two configs at once the one taken first is kept, the other is refused`() {
        // both are past the first look for a config before either is taken
        val barrier = CyclicBarrier(2)
        val held =
            ResticStore(
                object : ResticFileStorage by volume {
                    override fun stage(
                        repository: ResourceId,
                        file: ResticFile,
                        content: InputStream,
                        sha256: String?,
                        maxBytes: Long,
                    ): ResticStagedFile? {
                        barrier.await(10, TimeUnit.SECONDS)
                        return volume.stage(repository, file, content, sha256, maxBytes)
                    }
                },
            )
        val configs = listOf("first", "second")
        val pool = Executors.newFixedThreadPool(2)
        try {
            val results =
                configs
                    .map { config -> pool.submit<ResticFileSaveResult> { held.save(repository, ResticFile.config, config.byteInputStream()) } }
                    .map { it.get(30, TimeUnit.SECONDS) }
            results.toSet() shouldBe setOf(ResticFileSaveResult.Saved, ResticFileSaveResult.Exists)
            val kept = configs[results.indexOf(ResticFileSaveResult.Saved)]
            store.open(repository, ResticFile.config, 0, kept.length.toLong(), kept.length.toLong())!!.use { it.readAllBytes().decodeToString() } shouldBe kept
            store.usage(repository) shouldBe kept.length
        } finally {
            pool.shutdownNow()
        }
    }

    @Test
    fun `a content that is not the one of its name is not saved in either storage`() {
        listOf(false, true).forEach {
            s3 = it
            store.save(repository, file("the content"), "another content".byteInputStream()) shouldBe ResticFileSaveResult.Damaged
            store.exists(repository) shouldBe false
            store.usage(repository) shouldBe 0
        }
    }
}
