package io.pelle.sak.auth

import io.kotest.matchers.shouldBe
import io.kotest.matchers.string.shouldContain
import org.junit.jupiter.api.Test
import java.security.KeyPairGenerator
import java.security.spec.ECGenParameterSpec
import java.time.Clock
import java.time.Instant
import java.time.ZoneOffset
import java.util.Base64

class ApiSignatureTest {
    // the time of the vector, as the clock of the backend
    private fun signature(at: Long = TIMESTAMP) = ApiSignature(PUBLIC_KEY, "api.example.org", "/api", Clock.fixed(Instant.ofEpochSecond(at), ZoneOffset.UTC))

    private fun header(
        timestamp: Long = TIMESTAMP,
        nonce: String = NONCE,
        sig: String = SIGNATURE,
    ) = "SAK-ES384 ts=$timestamp,nonce=$nonce,sig=$sig"

    @Test
    fun `takes what sakadmin signs`() {
        ApiSignature.signedText("GET", "api.example.org", "/v1/config", TIMESTAMP, NONCE) shouldBe
            "sak-api-v1\nGET\napi.example.org\n/v1/config\n1767225600\n00112233445566778899aabbccddeeff\n" +
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        signature().refusal("GET", "/api/v1/config", header(), hasBody = false) shouldBe null
        // a minute away either way
        signature(TIMESTAMP + 60).refusal("GET", "/api/v1/config", header(), hasBody = false) shouldBe null
        signature(TIMESTAMP - 60).refusal("GET", "/api/v1/config", header(), hasBody = false) shouldBe null
    }

    @Test
    fun `takes a signature once`() {
        val signature = signature()
        signature.refusal("GET", "/api/v1/config", header(), hasBody = false) shouldBe null
        signature.refusal("GET", "/api/v1/config", header(), hasBody = false)!! shouldContain "seen before"
    }

    @Test
    fun `refuses a request signed for something else`() {
        val signature = signature()
        // another path, method or query; the host is the backend's own, not of the request
        signature.refusal("GET", "/api/v1/notes", header(), hasBody = false)!! shouldContain "does not hold"
        signature.refusal("GET", "/api/v1/config?x=1", header(), hasBody = false)!! shouldContain "does not hold"
        ApiSignature(PUBLIC_KEY, "api.other.org", "/api", Clock.fixed(Instant.ofEpochSecond(TIMESTAMP), ZoneOffset.UTC))
            .refusal("GET", "/api/v1/config", header(), hasBody = false)!! shouldContain "does not hold"
        // another time or nonce than signed
        signature.refusal("GET", "/api/v1/config", header(timestamp = TIMESTAMP + 1), hasBody = false)!! shouldContain "does not hold"
        signature.refusal("GET", "/api/v1/config", header(nonce = "f".repeat(32)), hasBody = false)!! shouldContain "does not hold"
        // another key
        ApiSignature(OTHER_PUBLIC_KEY, "api.example.org", "/api", Clock.fixed(Instant.ofEpochSecond(TIMESTAMP), ZoneOffset.UTC))
            .refusal("GET", "/api/v1/config", header(), hasBody = false) shouldBe "the signature does not hold"
    }

    @Test
    fun `a signed request only reads, whatever it is signed for (SEC-42)`() {
        listOf("POST", "PUT", "PATCH", "DELETE").forEach {
            signature().refusal(it, "/api/v1/config", header(), hasBody = false) shouldBe "a signed request only reads"
        }
    }

    @Test
    fun `refuses an old request, a body, another path and a header that is none`() {
        signature(TIMESTAMP + 121).refusal("GET", "/api/v1/config", header(), hasBody = false)!! shouldContain "120 seconds"
        signature(TIMESTAMP - 121).refusal("GET", "/api/v1/config", header(), hasBody = false)!! shouldContain "120 seconds"
        signature().refusal("GET", "/api/v1/config", header(), hasBody = true) shouldBe "a signed request carries no body"
        signature().refusal("GET", "/v1/config", header(), hasBody = false)!! shouldContain "not below /api"
        listOf("SAK-ES384 ", "SAK-ES384 ts=1,nonce=$NONCE", header(nonce = "xyz"), header(sig = "no base64!")).forEach {
            signature().refusal("GET", "/api/v1/config", it, hasBody = false) shouldBe
                if (it == header(nonce = "xyz")) "the nonce is no 32 hex characters" else "no ts, nonce or sig"
        }
    }

    companion object {
        // the vectors of sakadmin: API_PUBLIC_KEY_VECTOR in sak-admin-cli/src-tauri/src/core/keys.rs and
        // SIGNATURE_VECTOR in sak-admin-cli/src-tauri/src/core/config.rs, the key of `alpha` with
        // `a password of sixteen`
        const val PUBLIC_KEY = "BEI/FLlyoel43L571Mwpz6EwKzF/pnjEIbBOdn+cE/k9vGROaXLcxvej0MeNjZg3lYKWt9Ashq14ytJJnZCIqKs8SaYqfOCKMNjqKiiidzdQ4bz9dxP1zowVpH5mGU/9cw=="
        const val TIMESTAMP = 1_767_225_600L
        const val NONCE = "00112233445566778899aabbccddeeff"
        const val SIGNATURE = "BuC3/ZgDAwu2s0Kv3zTGda2NEDiGV8cBgmjM1cMsr7+LMBSgj87+4abbm+GYkoHQSMBHlkgfN41VuJybckEsQ/OoRHdZBrW9oLQDQUnBWZ46Rc8YaV1KaEzBvjl1hujB"

        // a p-384 key of its own, its uncompressed point
        val OTHER_PUBLIC_KEY: String =
            Base64.getEncoder().encodeToString(
                KeyPairGenerator.getInstance("EC").apply { initialize(ECGenParameterSpec("secp384r1")) }
                    .generateKeyPair().public.encoded.takeLast(97).toByteArray(),
            )
    }
}
