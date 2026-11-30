package io.pelle.sak.auth.model.api

import kotlinx.serialization.Serializable

// the nonce of the login request, when the link was asked for with one (an android app)
@Serializable
data class ExchangeRequest(
    val token: String,
    val nonce: String? = null,
) {
    // the token and the nonce never show, e.g. in a log line (SEC-62)
    override fun toString() = "ExchangeRequest(token=***, nonce=${nonce?.let { "***" }})"
}
