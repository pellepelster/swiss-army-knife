package io.pelle.sak.backend.hosting.model.api

import kotlinx.serialization.Serializable

@Serializable
data class BucketSecretResponse(
    val accessKeyId: String,
    val secretAccessKey: String,
) {
    // the secret never shows, e.g. in a log line (SEC-62)
    override fun toString() = "BucketSecretResponse(accessKeyId=$accessKeyId, secretAccessKey=***)"
}
