package io.pelle.sak.auth.model.api

import kotlinx.serialization.Serializable

@Serializable
data class ExchangeResponse(
    val sessionToken: String,
    val email: String,
    val expiresAt: String,
    val roles: List<String>,
    val redirect: String,
) {
    // the session and the address never show, e.g. in a log line (SEC-62)
    override fun toString() = "ExchangeResponse(sessionToken=***, email=***, expiresAt=$expiresAt, roles=$roles, redirect=$redirect)"
}
