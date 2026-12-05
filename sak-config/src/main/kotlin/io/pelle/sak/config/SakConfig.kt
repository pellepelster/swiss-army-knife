package io.pelle.sak.config

import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.descriptors.PrimitiveKind
import kotlinx.serialization.descriptors.PrimitiveSerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.nio.file.Path

@Serializable
data class SakConfig(
    // the name of the deployment the backend belongs to, written by the provisioning of the
    // server; GET /api/v1/info answers it
    val name: String = DEFAULT_NAME,
    // the dns mode of the deployment, written by the provisioning of the server like the name;
    // subdomain unless told, as sakadmin creates a deployment
    @SerialName("dns_mode")
    val dnsMode: DnsMode = DnsMode.SUBDOMAIN,
    // the public half of the ecdsa p-384 key sakadmin signs its requests to the api with, its
    // uncompressed point (97 bytes) as base64, derived from the password of the deployment and written by the provisioning of the
    // server; the key itself is nowhere on the server. Without it, the api takes sessions only
    @SerialName("api_public_key")
    val apiPublicKey: String? = null,
    @SerialName("data_dir")
    @Serializable(with = PathSerializer::class)
    val dataDir: Path,
    @SerialName("root_domain")
    val rootDomain: String,
    @SerialName("caddy_admin_url")
    val caddyAdminUrl: String = DEFAULT_CADDY_ADMIN_URL,
    // the bytes that stay free on the data volume: a write of user data (to a bucket, a repository of
    // restic, the file storage) starts only above it and stops when it falls below
    @SerialName("min_free_bytes")
    val minFreeBytes: Long = DEFAULT_MIN_FREE_BYTES,
    // sak-frontend and its login are only served when configured
    val auth: AuthConfig? = null,
    val logs: LogsConfig = LogsConfig(),
    // where the text discovery in the photos and recordings of notes goes; its api key and whether
    // it is turned on are settings (OpenRouterManager in sak-backend)
    val openrouter: OpenRouterConfig = OpenRouterConfig(),
    // the public addresses of the server the backend runs on, none e.g. locally
    val addresses: AddressesConfig = AddressesConfig(),
    val dns: DnsConfig = DnsConfig(),
    // the directory of the acme ca caddy gets the certificates from, e.g. the staging ca of let's
    // encrypt for tests; caddy's default issuers without
    @SerialName("acme_ca")
    val acmeCa: String? = null,
    // the version of sak the deployment runs, e.g. 0.1.15, written by the provisioning of the
    // server; the grocery app updates itself to it. None e.g. locally
    val version: String? = null,
) {
    init {
        require(apiPublicKey == null || runCatching { java.util.Base64.getDecoder().decode(apiPublicKey) }.getOrNull()?.let { it.size == 97 && it[0] == 4.toByte() } == true) {
            "the api_public_key is no p-384 public key, an uncompressed point of 97 bytes as base64"
        }
        require(SAK_NAME.matches(name)) {
            "the name '$name' is no valid name: 1 to $MAX_NAME_LENGTH lower case letters, digits and dashes, starting and ending with a letter or digit"
        }
    }

    // the secret keys never show, e.g. in a log line
    override fun toString() =
        "SakConfig(name=$name, dnsMode=$dnsMode, dataDir=$dataDir, rootDomain=$rootDomain, caddyAdminUrl=$caddyAdminUrl, minFreeBytes=$minFreeBytes, auth=$auth, logs=$logs, " +
            "openrouter=$openrouter, addresses=$addresses, dns=$dns)"

    val s3DataDir: Path get() = dataDir.resolve("s3")

    // the content of the file storage, each file below its resource id (MODEL-8)
    val filesDir: Path get() = dataDir.resolve("files")

    // the repositories of restic, each below its resource id (BACKUP-1, MODEL-8); a backup of the instance leaves them
    // out (BACKUP-4, sak-backend of the role backend)
    val resticDir: Path get() = dataDir.resolve("restic")

    // the domain the names of the deployment are below, by its dns mode: the root domain itself
    // (DOMAIN), or <name>.<root_domain> (SUBDOMAIN)
    val baseDomain: String get() =
        when (dnsMode) {
            DnsMode.DOMAIN -> rootDomain
            DnsMode.SUBDOMAIN -> "$name.$rootDomain"
        }

    // sak-frontend, its apps and their login: sak.<base_domain>
    val frontendHost: String get() = "$FRONTEND_LABEL.$baseDomain"

    // the api of sak-frontend below /v1 and the s3 api of the buckets: api.<base_domain>
    val apiHost: String get() = "$API_LABEL.$baseDomain"

    // the login links of sak-frontend point here
    val frontendUrl: String get() = auth?.frontendUrl ?: "https://$frontendHost"

    // each a comma separated list, written to backend.env by the provisioning of the server; the
    // backend does not start when one is no address of its family
    @Serializable
    data class AddressesConfig(
        @Serializable(with = Ipv4ListSerializer::class)
        val ipv4: List<String> = emptyList(),
        @Serializable(with = Ipv6ListSerializer::class)
        val ipv6: List<String> = emptyList(),
    )

    @Serializable
    data class DnsConfig(
        // the name servers the domains are checked with, by their address; each is asked
        // directly, a domain must point to the server at all of them
        val servers: List<String> = DEFAULT_DNS_SERVERS,
    ) {
        init {
            servers.forEach {
                require(runCatching { InetAddress.ofLiteral(it) }.isSuccess) { "the name server '$it' is no ip address" }
            }
        }
    }

    @Serializable
    data class LogsConfig(
        // the ingress access logs end up here, the access logs of the buckets are read from it
        @SerialName("victorialogs_url")
        // an http url; sak-logs, which asks it, refuses another one when the backend starts
        val victorialogsUrl: String = DEFAULT_VICTORIALOGS_URL,
    )

    @Serializable
    data class AuthConfig(
        // the addresses that sign in to sak-frontend as admins, compared case-insensitively; the
        // first one is the admin of the password login, who then also signs in by e-mail. Optional
        // with a mail server (multi user): without one the admin signs in with the password only;
        // the users an admin adds sign in by e-mail. None without a mail server
        val admins: List<String> = emptyList(),
        // the mail server of the login links (multi user); without it there is no e-mail login,
        // only the admin signs in, with the password (single user)
        val smtp: SmtpConfig? = null,
        // the argon2id hash (phc string) of the admin password, the deployment password sakadmin
        // derives it from; without it there is no password login
        @SerialName("admin_password")
        val adminPassword: String? = null,
        // overrides https://sak.<base_domain>, e.g. for local tests
        @SerialName("frontend_url")
        val frontendUrl: String? = null,
    ) {
        init {
            require(smtp != null || adminPassword != null) {
                "auth needs a way to sign in: smtp for the e-mail login, admin_password for the password login, or both"
            }
            require(adminPassword == null || adminPassword.startsWith("\$argon2id\$")) {
                "auth.admin_password is no argon2id hash (\$argon2id\$…)"
            }
        }


        // the hash never shows, e.g. in a log line
        override fun toString() =
            "AuthConfig(admins=$admins, smtp=$smtp, adminPassword=${if (adminPassword == null) "none" else "set"}, frontendUrl=$frontendUrl)"
    }

    @Serializable
    data class OpenRouterConfig(
        // a vision model that reads the text in photos, its id at openrouter
        val model: String = DEFAULT_OPENROUTER_MODEL,
        // a speech to text model that writes down recordings, its id at openrouter
        @SerialName("speech_model")
        val speechModel: String = DEFAULT_OPENROUTER_SPEECH_MODEL,
        val url: String = DEFAULT_OPENROUTER_URL,
    )

    @Serializable
    data class SmtpConfig(
        val host: String,
        val port: Int = 587,
        val username: String? = null,
        val password: String? = null,
        val from: String,
        // implicit tls (smtps, usually port 465) instead of starttls
        val tls: Boolean = false,
        // plain smtp, only meant for local test sinks
        val starttls: Boolean = true,
    ) {
        // the password never shows, e.g. in a log line
        override fun toString() = "SmtpConfig(host=$host, port=$port, username=$username, from=$from, tls=$tls, starttls=$starttls)"
    }

    companion object {
        // the first labels of the hosts of sak-frontend and the api below the base domain
        const val FRONTEND_LABEL = "sak"
        const val API_LABEL = "api"

        // the name of a backend that is no deployment, e.g. the one of `mise run local:run`
        const val DEFAULT_NAME = "local"


        // the prefix and the longest suffix of the cloud names of a deployment, sak-<name>-data
        // (RESOURCE_PREFIX and DATA_VOLUME_SUFFIX in sak-admin-cli/cloud)
        private const val RESOURCE_PREFIX = "sak-"
        private const val DATA_VOLUME_SUFFIX = "-data"

        // the longest a dns label may be
        private const val DNS_LABEL_LENGTH = 63

        const val MAX_NAME_LENGTH = DNS_LABEL_LENGTH - RESOURCE_PREFIX.length - DATA_VOLUME_SUFFIX.length

        // what sakadmin takes as a name (check_name in sak-admin-cli/cloud): a hostname label short
        // enough for sak-<name>-data
        private val SAK_NAME = Regex("[a-z0-9]([a-z0-9-]{0,${MAX_NAME_LENGTH - 2}}[a-z0-9])?")

        const val DEFAULT_CADDY_ADMIN_URL = "http://localhost:2019"

        // room for the database, the certificates of caddy and the logs to go on
        const val DEFAULT_MIN_FREE_BYTES = 2L * 1024 * 1024 * 1024

        const val DEFAULT_VICTORIALOGS_URL = "http://127.0.0.1:9428"

        const val DEFAULT_OPENROUTER_MODEL = "anthropic/claude-haiku-5.5"

        const val DEFAULT_OPENROUTER_SPEECH_MODEL = "openai/whisper-large-v3-turbo"

        const val DEFAULT_OPENROUTER_URL = "https://openrouter.ai/api/v1"

        // cloudflare, google and quad9, three operators that do not share a cache
        val DEFAULT_DNS_SERVERS = listOf("1.1.1.1", "8.8.8.8", "9.9.9.9")
    }
}

object PathSerializer : KSerializer<Path> {
    override val descriptor = PrimitiveSerialDescriptor("java.nio.file.Path", PrimitiveKind.STRING)

    override fun serialize(
        encoder: Encoder,
        value: Path,
    ) = encoder.encodeString(value.toString())

    override fun deserialize(decoder: Decoder): Path = Path.of(decoder.decodeString())
}

// a comma separated list of ip addresses of one family, e.g. "203.0.113.1, 203.0.113.2"; blanks
// around the commas and empty entries are left out
abstract class AddressListSerializer(
    private val family: Class<out InetAddress>,
    // e.g. ipv4
    private val name: String,
) : KSerializer<List<String>> {
    override val descriptor = PrimitiveSerialDescriptor("io.pelle.sak.config.${name}List", PrimitiveKind.STRING)

    override fun serialize(
        encoder: Encoder,
        value: List<String>,
    ) = encoder.encodeString(value.joinToString(","))

    override fun deserialize(decoder: Decoder): List<String> =
        decoder.decodeString().split(',').map { it.trim() }.filter { it.isNotEmpty() }.onEach {
            // a literal only, a host name would be looked up
            val address =
                try {
                    InetAddress.ofLiteral(it)
                } catch (_: IllegalArgumentException) {
                    null
                }
            require(family.isInstance(address)) { "'$it' is no $name address" }
        }
}

object Ipv4ListSerializer : AddressListSerializer(Inet4Address::class.java, "ipv4")

object Ipv6ListSerializer : AddressListSerializer(Inet6Address::class.java, "ipv6")
