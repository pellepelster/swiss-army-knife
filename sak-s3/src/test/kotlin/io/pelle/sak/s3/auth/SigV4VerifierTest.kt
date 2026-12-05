package io.pelle.sak.s3.auth

import io.pelle.sak.s3.S3AccessCallback
import io.pelle.sak.s3.S3AccessResult
import io.pelle.sak.s3.S3Operation
import io.kotest.matchers.shouldBe
import io.kotest.matchers.types.shouldBeInstanceOf
import org.junit.jupiter.api.Test
import software.amazon.awssdk.http.ContentStreamProvider
import software.amazon.awssdk.http.SdkHttpMethod
import software.amazon.awssdk.http.SdkHttpRequest
import software.amazon.awssdk.http.auth.aws.signer.AwsV4FamilyHttpSigner
import software.amazon.awssdk.http.auth.aws.signer.AwsV4HttpSigner
import software.amazon.awssdk.http.auth.spi.signer.SignedRequest
import software.amazon.awssdk.identity.spi.AwsCredentialsIdentity
import java.security.MessageDigest
import java.time.Clock
import java.time.Duration
import java.time.Instant
import java.time.ZoneOffset
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

class SigV4VerifierTest {
    private val callback =
        object : S3AccessCallback {
            override fun resolveSecretKey(
                accessKeyId: String,
                bucket: String?,
            ) = if (accessKeyId == ACCESS_KEY_ID) SECRET_KEY else null

            override fun checkAccess(
                accessKeyId: String,
                bucket: String,
                operation: S3Operation,
                key: String?,
            ) = S3AccessResult.GRANTED
        }

    private val verifier = SigV4Verifier(callback, Duration.ofMinutes(15))

    private fun sign(
        method: SdkHttpMethod,
        path: String,
        query: Map<String, String> = emptyMap(),
        payload: ByteArray? = null,
        signPayload: Boolean = false,
        accessKeyId: String = ACCESS_KEY_ID,
        secretKey: String = SECRET_KEY,
    ): SignedRequest {
        val request =
            SdkHttpRequest
                .builder()
                .method(method)
                .protocol("http")
                .host("localhost")
                .port(8080)
                .encodedPath(path)
                .apply { query.forEach { (name, value) -> appendRawQueryParameter(name, value) } }
                .build()

        return AwsV4HttpSigner.create().sign {
            it
                .identity(AwsCredentialsIdentity.create(accessKeyId, secretKey))
                .request(request)
                .payload(payload?.let { bytes -> ContentStreamProvider { bytes.inputStream() } })
                .putProperty(AwsV4HttpSigner.SERVICE_SIGNING_NAME, "s3")
                .putProperty(AwsV4HttpSigner.REGION_NAME, "us-east-1")
                .putProperty(AwsV4FamilyHttpSigner.PAYLOAD_SIGNING_ENABLED, signPayload)
                .putProperty(AwsV4HttpSigner.DOUBLE_URL_ENCODE, false)
                .putProperty(AwsV4HttpSigner.NORMALIZE_PATH, false)
        }
    }

    private fun toSigV4Request(signed: SignedRequest): SigV4Request {
        val request = signed.request()
        return SigV4Request(
            method = request.method().name,
            rawUri = request.encodedPath(),
            rawQuery = request.uri.rawQuery,
            headers = request.headers().mapKeys { it.key.lowercase() },
        )
    }

    @Test
    fun `accepts a get request signed by the aws sdk`() {
        val signed = sign(SdkHttpMethod.GET, "/s3/bucket1", query = mapOf("list-type" to "2", "prefix" to "a%20b/c"))

        verifier.verify(toSigV4Request(signed)) shouldBe SigV4Result.Authenticated(ACCESS_KEY_ID)
    }

    @Test
    fun `accepts a valueless query parameter as sent for multipart uploads`() {
        val signed = sign(SdkHttpMethod.POST, "/s3/bucket1/key.bin", query = mapOf("uploads" to ""))

        verifier.verify(toSigV4Request(signed)) shouldBe SigV4Result.Authenticated(ACCESS_KEY_ID)
    }

    @Test
    fun `accepts an encoded object key path`() {
        val signed = sign(SdkHttpMethod.PUT, "/s3/bucket1/css/a%20file%20%28v2%29.css")

        verifier.verify(toSigV4Request(signed)) shouldBe SigV4Result.Authenticated(ACCESS_KEY_ID)
    }

    @Test
    fun `accepts a put request with signed payload hash`() {
        val signed = sign(SdkHttpMethod.PUT, "/s3/bucket1/data.bin", payload = "hello world".toByteArray(), signPayload = true)

        verifier.verify(toSigV4Request(signed)) shouldBe SigV4Result.Authenticated(ACCESS_KEY_ID)
    }

    @Test
    fun `accepts a put request with unsigned payload`() {
        val signed = sign(SdkHttpMethod.PUT, "/s3/bucket1/data.bin", payload = "hello world".toByteArray(), signPayload = false)

        verifier.verify(toSigV4Request(signed)) shouldBe SigV4Result.Authenticated(ACCESS_KEY_ID)
    }

    @Test
    fun `verifies the get object example of the aws s3 documentation`() {
        val exampleCallback =
            object : S3AccessCallback {
                override fun resolveSecretKey(
                    accessKeyId: String,
                    bucket: String?,
                ) = if (accessKeyId == "AKIAIOSFODNN7EXAMPLE") "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY" else null

                override fun checkAccess(
                    accessKeyId: String,
                    bucket: String,
                    operation: S3Operation,
                    key: String?,
                ) = S3AccessResult.GRANTED
            }
        val fixedClock = Clock.fixed(Instant.parse("2013-05-24T00:00:00Z"), ZoneOffset.UTC)

        val result =
            SigV4Verifier(exampleCallback, Duration.ofMinutes(15), fixedClock).verify(
                SigV4Request(
                    method = "GET",
                    rawUri = "/test.txt",
                    rawQuery = null,
                    headers =
                        mapOf(
                            "host" to listOf("examplebucket.s3.amazonaws.com"),
                            "range" to listOf("bytes=0-9"),
                            "x-amz-content-sha256" to listOf(SigV4Verifier.EMPTY_BODY_SHA256),
                            "x-amz-date" to listOf("20130524T000000Z"),
                            "authorization" to
                                listOf(
                                    "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, " +
                                        "SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, " +
                                        "Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41",
                                ),
                        ),
                ),
            )

        result shouldBe SigV4Result.Authenticated("AKIAIOSFODNN7EXAMPLE")
    }

    // a GET of / signed as the verifier does, with a scope and signed headers of the test's choice
    private fun signManually(
        scopeDate: String = "20150830",
        region: String = "us-east-1",
        service: String = "s3",
        signedHeaders: List<String> = listOf("host", "x-amz-date"),
    ): SigV4Request {
        val amzDate = "20150830T123600Z"
        val headers = mapOf("host" to "localhost:8080", "x-amz-date" to amzDate)
        val scope = "$scopeDate/$region/$service/aws4_request"
        val canonicalRequest =
            "GET\n/\n\n" + signedHeaders.joinToString("") { "$it:${headers.getValue(it)}\n" } + "\n" +
                signedHeaders.joinToString(";") + "\n" + SigV4Verifier.EMPTY_BODY_SHA256
        val stringToSign = "${SigV4Verifier.ALGORITHM}\n$amzDate\n$scope\n${sha256Hex(canonicalRequest)}"
        val signingKey =
            listOf(scopeDate, region, service, "aws4_request").fold("AWS4$SECRET_KEY".toByteArray()) { key, part -> hmac(key, part) }
        val authorization =
            "${SigV4Verifier.ALGORITHM} Credential=$ACCESS_KEY_ID/$scope, SignedHeaders=${signedHeaders.joinToString(";")}, " +
                "Signature=${hmac(signingKey, stringToSign).toHex()}"
        return SigV4Request("GET", "/", null, headers.mapValues { listOf(it.value) } + ("authorization" to listOf(authorization)))
    }

    private val manualVerifier =
        SigV4Verifier(callback, Duration.ofMinutes(15), Clock.fixed(Instant.parse("2015-08-30T12:36:00Z"), ZoneOffset.UTC))

    private fun sha256Hex(value: String) = MessageDigest.getInstance("SHA-256").digest(value.toByteArray()).toHex()

    private fun hmac(
        key: ByteArray,
        value: String,
    ) = Mac.getInstance("HmacSHA256").run {
        init(SecretKeySpec(key, "HmacSHA256"))
        doFinal(value.toByteArray())
    }

    private fun ByteArray.toHex() = joinToString("") { "%02x".format(it) }

    private fun SigV4Result.shouldBeMalformed() {
        val rejected = shouldBeInstanceOf<SigV4Result.Rejected>()
        rejected.code shouldBe "InvalidRequest"
        rejected.status shouldBe 400
    }

    @Test
    fun `accepts a correctly signed request with any region`() {
        manualVerifier.verify(signManually()) shouldBe SigV4Result.Authenticated(ACCESS_KEY_ID)
        manualVerifier.verify(signManually(region = "auto")) shouldBe SigV4Result.Authenticated(ACCESS_KEY_ID)
    }

    @Test
    fun `rejects a request whose signed headers do not contain host`() {
        manualVerifier.verify(signManually(signedHeaders = listOf("x-amz-date"))).shouldBeMalformed()
    }

    @Test
    fun `rejects a request with empty signed headers`() {
        manualVerifier.verify(signManually(signedHeaders = emptyList())).shouldBeMalformed()
    }

    @Test
    fun `rejects a scope date that is not the date of x-amz-date`() {
        manualVerifier.verify(signManually(scopeDate = "20150829")).shouldBeMalformed()
    }

    @Test
    fun `rejects a scope service that is not s3`() {
        manualVerifier.verify(signManually(service = "service")).shouldBeMalformed()
    }

    @Test
    fun `rejects a scope that does not end with aws4_request`() {
        val request = signManually()
        val authorization = request.header("authorization")!!.replace("/aws4_request", "/aws5_request")

        manualVerifier.verify(request.copy(headers = request.headers + ("authorization" to listOf(authorization)))).shouldBeMalformed()
    }

    @Test
    fun `rejects a request signed with a wrong secret`() {
        val signed = sign(SdkHttpMethod.GET, "/s3/bucket1", secretKey = "wrong-secret")

        val result = verifier.verify(toSigV4Request(signed)).shouldBeInstanceOf<SigV4Result.Rejected>()
        result.code shouldBe "SignatureDoesNotMatch"
        result.status shouldBe 403
    }

    @Test
    fun `rejects an unknown access key id`() {
        val signed = sign(SdkHttpMethod.GET, "/s3/bucket1", accessKeyId = "UNKNOWNKEY")

        val result = verifier.verify(toSigV4Request(signed)).shouldBeInstanceOf<SigV4Result.Rejected>()
        result.code shouldBe "InvalidAccessKeyId"
        result.status shouldBe 403
    }

    @Test
    fun `rejects a request outside the allowed clock skew`() {
        val skewedVerifier =
            SigV4Verifier(callback, Duration.ofMinutes(15), Clock.offset(Clock.systemUTC(), Duration.ofHours(2)))
        val signed = sign(SdkHttpMethod.GET, "/s3/bucket1")

        val result = skewedVerifier.verify(toSigV4Request(signed)).shouldBeInstanceOf<SigV4Result.Rejected>()
        result.code shouldBe "RequestTimeTooSkewed"
        result.status shouldBe 403
    }

    @Test
    fun `rejects a request without authorization header`() {
        val result =
            verifier
                .verify(SigV4Request("GET", "/s3/bucket1", null, emptyMap()))
                .shouldBeInstanceOf<SigV4Result.Rejected>()

        result.code shouldBe "AccessDenied"
        result.status shouldBe 403
    }

    @Test
    fun `rejects presigned url requests as not implemented`() {
        val result =
            verifier
                .verify(SigV4Request("GET", "/s3/bucket1/key.txt", "X-Amz-Signature=abcdef&X-Amz-Algorithm=AWS4-HMAC-SHA256", emptyMap()))
                .shouldBeInstanceOf<SigV4Result.Rejected>()

        result.code shouldBe "NotImplemented"
        result.status shouldBe 501
    }

    @Test
    fun `passes the request bucket to the access callback`() {
        val buckets = mutableListOf<String?>()
        val capturingCallback =
            object : S3AccessCallback {
                override fun resolveSecretKey(
                    accessKeyId: String,
                    bucket: String?,
                ): String? {
                    buckets.add(bucket)
                    return SECRET_KEY
                }

                override fun checkAccess(
                    accessKeyId: String,
                    bucket: String,
                    operation: S3Operation,
                    key: String?,
                ) = S3AccessResult.GRANTED
            }
        val capturingVerifier = SigV4Verifier(capturingCallback, Duration.ofMinutes(15))

        capturingVerifier.verify(toSigV4Request(sign(SdkHttpMethod.GET, "/s3/bucket1")).copy(bucket = "bucket1"))
        capturingVerifier.verify(toSigV4Request(sign(SdkHttpMethod.GET, "/s3/bucket1")))

        buckets shouldBe listOf("bucket1", null)
    }

    @Test
    fun `rejects a tampered request`() {
        val signed = sign(SdkHttpMethod.GET, "/s3/bucket1", query = mapOf("prefix" to "original"))
        val tampered = toSigV4Request(signed).copy(rawQuery = "prefix=tampered")

        verifier.verify(tampered).shouldBeInstanceOf<SigV4Result.Rejected>().code shouldBe "SignatureDoesNotMatch"
    }

    companion object {
        private const val ACCESS_KEY_ID = "test-access-key"
        private const val SECRET_KEY = "test-secret-key"
    }
}
