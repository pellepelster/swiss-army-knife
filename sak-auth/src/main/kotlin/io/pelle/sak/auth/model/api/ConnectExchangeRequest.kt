package io.pelle.sak.auth.model.api

import kotlinx.serialization.Serializable

// the token of the QR code an app scanned, or the one the web app handed a desktop app on the
// loopback with the pkce verifier of its challenge (SECURITY-3)
@Serializable
data class ConnectExchangeRequest(
    val token: String,
    val verifier: String? = null,
) {
    // the token and the verifier never show, e.g. in a log line (SEC-62)
    override fun toString() = "ConnectExchangeRequest(token=***, verifier=${verifier?.let { "***" }})"
}
