package io.pelle.sak.auth.model.api

import kotlinx.serialization.Serializable

// redirect is a path of the app to go to once signed in. An android app sends a nonce, a random
// value it keeps: the link signs in only with it, so a link of another login can not sign the app
// in (login CSRF)
@Serializable
data class LoginRequest(
    val email: String,
    val redirect: String? = null,
    val client: LoginClientRequest = LoginClientRequest.WEB,
    val nonce: String? = null,
) {
    // the address and the nonce never show, e.g. in a log line (SEC-62)
    override fun toString() = "LoginRequest(email=***, redirect=$redirect, client=$client, nonce=${nonce?.let { "***" }})"
}
