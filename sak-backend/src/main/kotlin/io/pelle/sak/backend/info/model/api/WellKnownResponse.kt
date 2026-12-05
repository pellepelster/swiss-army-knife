package io.pelle.sak.backend.info.model.api

import kotlinx.serialization.Serializable

// what /.well-known/sak.json answers at the SAK address and at the api address (SERVER-6): where
// the api is, the SAK address and the name of the deployment, e.g.
// {"api": "https://api.example.org/v1", "sak": "https://sak.example.org", "name": "alpha"}
@Serializable
data class WellKnownResponse(
    val api: String,
    val sak: String,
    val name: String,
)
