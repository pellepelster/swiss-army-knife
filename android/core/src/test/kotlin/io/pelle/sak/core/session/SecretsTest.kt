package io.pelle.sak.core.session

import io.pelle.sak.api.model.ConnectExchangeRequest
import io.pelle.sak.api.model.ExchangeRequest
import io.pelle.sak.api.model.ExchangeResponse
import io.pelle.sak.api.model.LoginRequest
import io.pelle.sak.api.model.PasswordLoginRequest
import io.pelle.sak.api.model.WhoAmIResponse
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Instant

// a type that holds a secret never shows it as text, e.g. in a log line or the message of a failed
// test (AGENT.md, "Privacy in the code"); neither the address of the user. The models of the api are
// generated, their toString is set in android/api/build.gradle.kts
class SecretsTest {
    @Test
    fun `no token, nonce, verifier, password or address is in the text of the session or a model of the login (SEC-62)`() {
        val at = Instant.parse("2026-11-27T10:00:00Z")
        val pending = PendingLogin("https://api.example.org/v1", at, "nonce-secret")
        listOf(
            pending,
            Stored("https://api.example.org/v1", "https://sak.example.org", "session-secret", "anna@example.org", at, pending),
            ExchangeRequest("login-secret", "nonce-secret"),
            ExchangeResponse("session-secret", "anna@example.org", "2026-11-27T10:00:00Z", listOf("user"), "/notes"),
            ConnectExchangeRequest("connect-secret", "verifier-secret"),
            LoginRequest("anna@example.org", "/notes", nonce = "nonce-secret"),
            PasswordLoginRequest("password-secret", "/notes"),
            WhoAmIResponse("anna@example.org", listOf("user"), "Anna", "2026-11-27T10:00:00Z"),
        ).forEach { value ->
            val text = value.toString()
            assertTrue(text, text.startsWith(value::class.simpleName!!))
            assertFalse(text, "secret" in text)
            assertFalse(text, "anna@example.org" in text)
            assertFalse(text, "Anna" in text)
        }
        // what is no secret stays, to tell the values apart
        assertTrue(Stored(address = "https://sak.example.org").toString().contains("https://sak.example.org"))
        assertTrue(Stored().toString().contains("token=null"))
    }
}
