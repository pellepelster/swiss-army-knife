package io.pelle.sak.auth

import io.kotest.matchers.string.shouldContain
import io.kotest.matchers.string.shouldNotContain
import io.pelle.sak.auth.model.api.ConnectExchangeRequest
import io.pelle.sak.auth.model.api.ExchangeRequest
import io.pelle.sak.auth.model.api.ExchangeResponse
import io.pelle.sak.auth.model.api.LoginRequest
import io.pelle.sak.auth.model.api.PasswordLoginRequest
import org.junit.jupiter.api.Test
import java.time.Instant

// a type that holds a secret never shows it as text, e.g. in a log line or an exception (AGENT.md,
// "Privacy in the code"); neither the address of a user
class SecretsTest {
    private val at = Instant.parse("2026-11-27T10:00:00Z")

    @Test
    fun `no token, nonce, verifier, password or address is in the text of a type of the login (SEC-62)`() {
        listOf(
            SessionToken("session-secret", "anna@example.org", at, withPassword = true),
            ConnectToken("connect-secret", "id-1", at),
            ExchangeRequest("login-secret", "nonce-secret"),
            ExchangeResponse("session-secret", "anna@example.org", "2026-11-27T10:00:00Z", listOf("user"), "/notes"),
            ConnectExchangeRequest("connect-secret", "verifier-secret"),
            LoginRequest("anna@example.org", "/notes", nonce = "nonce-secret"),
            PasswordLoginRequest("password-secret", "/notes"),
        ).forEach { value ->
            val text = value.toString()
            text shouldContain value::class.simpleName!!
            text shouldNotContain "secret"
            text shouldNotContain "anna@example.org"
        }
        // what is no secret stays, to tell the values apart
        ConnectToken("connect-secret", "id-1", at).toString() shouldContain "id-1"
        ExchangeRequest("login-secret").toString() shouldContain "nonce=null"
    }
}
