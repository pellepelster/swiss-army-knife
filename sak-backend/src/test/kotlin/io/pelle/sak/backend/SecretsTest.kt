package io.pelle.sak.backend

import io.kotest.matchers.string.shouldContain
import io.kotest.matchers.string.shouldNotContain
import io.pelle.sak.backend.deployment.model.api.SmtpConfigResponse
import io.pelle.sak.backend.hosting.model.api.BucketSecretResponse
import org.junit.jupiter.api.Test

// a type that holds a secret never shows it as text, e.g. in a log line or an exception (AGENT.md,
// "Privacy in the code")
class SecretsTest {
    @Test
    fun `no password of the mail server and no secret of a bucket is in their text (SEC-62)`() {
        SmtpConfigResponse("mail.example.org", 465, "sak", true, "password-secret", "sak@example.org", tls = true, starttls = false)
            .toString()
            .let {
                it shouldNotContain "secret"
                it shouldContain "mail.example.org"
                it shouldContain "password=***"
            }
        SmtpConfigResponse("mail.example.org", 25, null, false, null, "sak@example.org", tls = false, starttls = false)
            .toString() shouldContain "password=null"
        BucketSecretResponse("AKIDEXAMPLE", "wJalrXUtnFEMI").toString().let {
            it shouldNotContain "wJalrXUtnFEMI"
            it shouldContain "AKIDEXAMPLE"
            it shouldContain "secretAccessKey=***"
        }
    }
}
