package io.pelle.sak.testing

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import java.io.File

// the operations of openapi.json at the root of the repository (the test property sak.openapi), so the
// fake backend refuses a request the api does not have: a path or a method of an api of an app that
// went from the backend, or was never there, fails the test that makes it
object ApiSpec {
    private val methods = setOf("get", "put", "post", "delete", "patch", "head")

    // each path of the document as a pattern, a parameter any one segment, with its methods
    private val operations: List<Pair<Regex, Set<String>>> by lazy {
        val file =
            System.getProperty("sak.openapi")?.let(::File)
                ?: error("the test property sak.openapi names no openapi.json (SakApiSpec of build-logic)")
        val paths = Json.parseToJsonElement(file.readText()).jsonObject.getValue("paths").jsonObject
        paths.map { (path, operations) ->
            val pattern = path.split('/').joinToString("/") { if (it.startsWith('{')) "[^/]+" else Regex.escape(it) }
            Regex(pattern) to operations.jsonObject.keys.filter { it in methods }.toSet()
        }
    }

    // whether the api has the method at the path a client asked for: below the api of the fake backend
    // (URL, /v1/…) or of the same origin (/api/v1/…), or the well-known path of a SAK address
    fun has(
        method: String,
        encodedPath: String,
    ): Boolean {
        val path = if (encodedPath.startsWith("/v1/")) "/api$encodedPath" else encodedPath
        return operations.any { (pattern, methods) -> pattern.matches(path) && method.lowercase() in methods }
    }

    // fails the test, not only the request: an Error, which the models do not catch as a failure of the
    // api
    fun check(
        method: String,
        encodedPath: String,
    ) {
        if (!has(method, encodedPath)) throw AssertionError("$method $encodedPath is not in openapi.json")
    }
}
