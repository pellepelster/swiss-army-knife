package io.pelle.sak.backend.info

import io.kotest.matchers.shouldBe
import io.pelle.sak.config.DnsMode
import io.pelle.sak.config.SakConfig
import org.junit.jupiter.api.Test
import java.nio.file.Path

class SakWellKnownTest {
    private fun config(dnsMode: DnsMode) = SakConfig(dataDir = Path.of("/data"), name = "alpha", rootDomain = "example.org", dnsMode = dnsMode)

    @Test
    fun `the SAK address and the api address lead to the hosts of their base domain, of the dns mode`() {
        val domain = Addresses(api = "https://api.example.org/v1", sak = "https://sak.example.org")
        addresses(config(DnsMode.DOMAIN), "https", "sak.example.org", 443) shouldBe domain
        addresses(config(DnsMode.DOMAIN), "https", "api.example.org", 443) shouldBe domain
        // caddy talks http to the backend, the hosts are https nevertheless
        addresses(config(DnsMode.DOMAIN), "http", "api.example.org", 80) shouldBe domain

        val subdomain = Addresses(api = "https://api.alpha.example.org/v1", sak = "https://sak.alpha.example.org")
        addresses(config(DnsMode.SUBDOMAIN), "https", "sak.alpha.example.org", 443) shouldBe subdomain
        addresses(config(DnsMode.SUBDOMAIN), "https", "api.alpha.example.org", 443) shouldBe subdomain
    }

    @Test
    fun `any other address leads to its own origin, the api below it`() {
        // the dev server of local:run, from the emulator
        addresses(config(DnsMode.DOMAIN), "http", "10.0.2.2", 4200) shouldBe Addresses(api = "http://10.0.2.2:4200/api/v1", sak = "http://10.0.2.2:4200")
        addresses(config(DnsMode.DOMAIN), "http", "localhost", 80) shouldBe Addresses(api = "http://localhost/api/v1", sak = "http://localhost")
        addresses(config(DnsMode.DOMAIN), "https", "other.example.org", 443) shouldBe Addresses(api = "https://other.example.org/api/v1", sak = "https://other.example.org")
        // the hosts of another base domain are no hosts of this deployment
        addresses(config(DnsMode.SUBDOMAIN), "https", "api.example.org", 443) shouldBe Addresses(api = "https://api.example.org/api/v1", sak = "https://api.example.org")
    }
}
