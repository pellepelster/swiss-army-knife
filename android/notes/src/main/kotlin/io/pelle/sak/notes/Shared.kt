package io.pelle.sak.notes

import android.content.Intent

// what another app shares with the notes: its photos (content uris) and a text, e.g. a caption
data class Shared<T>(
    val photos: List<T>,
    val text: String,
)

// the photos and the text of a SEND or SEND_MULTIPLE; null for another intent or one without a photo.
// The type is checked again: an intent that names this activity skips the filters of the manifest
fun <T> shared(
    action: String?,
    type: String?,
    streams: List<T?>,
    text: CharSequence?,
): Shared<T>? {
    if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) return null
    if (type?.startsWith("image/") != true) return null
    val photos = streams.filterNotNull()
    if (photos.isEmpty()) return null
    return Shared(photos, text?.toString().orEmpty())
}

// SEC-59: whether a shared stream is read. Only a content uri of another app: not a file (one of this app
// would be read with its own rights) or another scheme (android.resource), not a uri of a provider of this
// app (ownAuthorities, e.g. the camera file of <package>.photos). A "user@" before the authority is
// dropped, as ContentResolver does
fun readable(
    scheme: String?,
    authority: String?,
    ownAuthorities: Set<String>,
): Boolean {
    if (scheme != "content") return false
    val provider = authority?.substringAfterLast('@')?.lowercase()
    if (provider.isNullOrEmpty()) return false
    return ownAuthorities.none { it.lowercase() == provider }
}
