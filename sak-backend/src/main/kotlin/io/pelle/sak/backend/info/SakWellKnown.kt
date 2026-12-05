package io.pelle.sak.backend.info

import io.ktor.server.routing.route
import io.ktor.http.CacheControl
import io.ktor.server.plugins.origin
import io.ktor.server.request.host
import io.ktor.server.request.port
import io.ktor.server.response.cacheControl
import io.ktor.server.response.respond
import io.ktor.server.routing.Route
import io.ktor.server.routing.get
import io.pelle.sak.api.installApi
import io.pelle.sak.api.API_PATH_PREFIX
import io.pelle.sak.api.API_VERSION
import io.pelle.sak.backend.info.model.api.WellKnownResponse
import io.pelle.sak.config.SakConfig

// the path at the SAK address and at the api address that tells about the deployment (SERVER-6,
// RFC 8615)
const val WELL_KNOWN_PATH = "/.well-known/sak.json"

// how long a client may keep the answer, in seconds
private const val WELL_KNOWN_MAX_AGE_SECONDS = 3600

// where the api of the deployment is, its SAK address and its name, without a session: the Android
// apps ask the user for the SAK address and find the api here. At sak.<base domain> and
// api.<base domain> these are the hosts of the deployment; at any other address, the dev server of
// local:run or the backend itself, the api is /api/v1 of the same origin and the SAK address the
// origin itself
fun Route.wellKnown(config: SakConfig) {
    route(WELL_KNOWN_PATH) {
        // json for this path only, not for the pages of the web app around it
        installApi()

        get {
            val addresses = addresses(config, call.request.origin.scheme, call.request.host(), call.request.port())
            call.response.cacheControl(CacheControl.MaxAge(WELL_KNOWN_MAX_AGE_SECONDS))
            call.respond(WellKnownResponse(api = addresses.api, sak = addresses.sak, name = config.name))
        }
    }
}

// the api and the SAK address of the deployment, as a request sees them
internal data class Addresses(
    val api: String,
    val sak: String,
)

// the addresses of the deployment a request came to: its own hosts, over https, for a request to
// sak.<base domain> or api.<base domain>; else the origin of the request, its port only when it is
// not the default of its scheme, with the api at /api/v1 of it
internal fun addresses(
    config: SakConfig,
    scheme: String,
    host: String,
    port: Int,
): Addresses {
    if (host == config.frontendHost || host == config.apiHost) {
        return Addresses(api = "https://${config.apiHost}$API_VERSION", sak = "https://${config.frontendHost}")
    }
    val defaultPort = (scheme == "https" && port == 443) || (scheme == "http" && port == 80)
    val origin = "$scheme://$host${if (defaultPort) "" else ":$port"}"
    return Addresses(api = "$origin$API_PATH_PREFIX$API_VERSION", sak = origin)
}
