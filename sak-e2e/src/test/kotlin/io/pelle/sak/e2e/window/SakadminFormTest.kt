package io.pelle.sak.e2e.window

import com.microsoft.playwright.Browser
import com.microsoft.playwright.Page
import com.microsoft.playwright.Playwright
import com.microsoft.playwright.assertions.PlaywrightAssertions.assertThat
import io.pelle.sak.e2e.util.openWindow
import io.pelle.sak.e2e.util.window
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import org.junit.jupiter.api.AfterAll
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.BeforeAll
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestInstance

// the form of a create, a deploy and a destroy: the root domain with its dns modes, the mail server
// with its sender and its test e-mail, and what fills the form. `mise run backup:test:window`
@Tag("window")
@TestInstance(TestInstance.Lifecycle.PER_CLASS)
class SakadminFormTest {
    private lateinit var playwright: Playwright
    private lateinit var browser: Browser

    @BeforeAll
    fun start() {
        playwright = Playwright.create()
        browser = playwright.chromium().launch()
    }

    @AfterAll
    fun stop() {
        browser.close()
        playwright.close()
    }

    // the list of the deployments, with two root domains: one for both dns modes, one with a note for
    // `subdomain` only. `defaults` and `settings` replace those of the fixtures
    private fun form(
        defaults: String = "{}",
        settings: String = "{}",
        test: (Page) -> Unit,
    ) {
        browser.window().use { context ->
            context.addInitScript(
                """
                (() => {
                  const { invoke } = window.__TAURI__.core;
                  const changed = {
                    root_domains: () => [
                      { name: 'a.example', dnsModes: ['domain', 'subdomain'], note: null },
                      { name: 'b.example', dnsModes: ['subdomain'], note: 'taken by beta' },
                    ],
                    deployment_defaults: (answer) => ({ ...answer, ...$defaults }),
                    deployment_settings: (answer) => ({ ...answer, ...$settings }),
                  };
                  window.__TAURI__.core.invoke = async (command, args) => {
                    const answer = await invoke(command, args);
                    return changed[command] ? changed[command](answer) : answer;
                  };
                })();
                """.trimIndent(),
            )
            val page = context.openWindow(pace = 0.05)
            page.locator("#providers-add").click()
            page.locator("#provider-types button").first().click()
            page.locator("#token-input").fill("kGq7XnL2cVb9WmR4tYp8sZ1aD6fH3jK5eQ0uI2oP7lN9xC4vB8mT1rE6yU3wA5sD")
            page.locator("#token-add").click()
            page.locator("#providers-next").click()
            test(page)
        }
    }

    private fun Page.create() {
        locator("#deployments-create").click()
        assertThat(locator("#view-create")).isVisible()
    }

    // the list of the fixtures has the deployment from its second answer on
    private fun Page.openDeployment() {
        create()
        locator("#create-cancel").click()
        locator("#deployments .deployment-open").first().click()
        locator("#password-input").fill("correct horse battery staple")
        locator("#password-next").click()
        assertThat(locator("#view-deployment")).isVisible()
    }

    // the arguments of the newest call of `command`
    private fun Page.call(command: String): JsonObject {
        waitForFunction("command => window.__sakCalls.some((call) => call.command === command)", command)
        val args =
            evaluate("command => JSON.stringify(window.__sakCalls.filter((call) => call.command === command).at(-1).args)", command)
        return Json.parseToJsonElement(args.toString()).jsonObject
    }

    private fun json(text: String) = Json.parseToJsonElement(text).jsonObject

    @Test
    fun `the root domain decides the dns modes, its note and the sender until one is given`() {
        form { page ->
            page.create()
            val root = page.locator("#create-root-domain")
            val sender = page.locator("#create-smtp-from")
            val domain = page.locator("#create-dns-mode-domain")
            assertThat(root).hasValue("a.example")
            assertThat(sender).hasValue("noreply@a.example")
            assertThat(page.locator("#create-root-domain-note")).isHidden()
            domain.check()
            assertThat(page.locator("#create-dns-mode-hint")).containsText("a.example")

            root.selectOption("b.example")
            assertThat(domain).isDisabled()
            assertThat(page.locator("#create-dns-mode-subdomain")).isChecked()
            assertThat(page.locator("#create-root-domain-note")).hasText("taken by beta")
            assertThat(page.locator("#create-dns-mode-hint")).containsText("b.example")
            assertThat(sender).hasValue("noreply@b.example")

            page.locator("#create-user-mode-multi").check()
            sender.fill("sak@mail.example")
            root.selectOption("a.example")
            assertThat(domain).isEnabled()
            assertThat(sender).hasValue("sak@mail.example")
            // without a given one it follows the root domain again
            sender.fill("")
            root.selectOption("b.example")
            assertThat(sender).hasValue("noreply@b.example")
        }
    }

    @Test
    fun `several users need a mail server, whose test e-mail has the values of the form`() {
        form { page ->
            page.create()
            val plan = page.locator("#create-plan")
            val test = page.locator("#create-smtp-test")
            assertThat(page.locator("#create-smtp")).isHidden()
            assertThat(plan).isEnabled()
            page.locator("#create-user-mode-multi").check()
            assertThat(page.locator("#create-smtp")).isVisible()
            assertThat(plan).isDisabled()
            assertThat(test).isDisabled()

            page.locator("#create-name").fill("family")
            page.locator("#create-admin-email").fill("admin@example.org")
            page.locator("#create-smtp-host").fill("smtp.example.org")
            page.locator("#create-smtp-port").fill("2525")
            page.locator("#create-smtp-username").fill("mailer")
            page.locator("#create-smtp-password").fill("secret")
            page.locator("#create-smtp-starttls").uncheck()
            assertThat(plan).isEnabled()
            assertThat(test).isEnabled()

            // a cancel sends nothing
            test.click()
            assertThat(page.locator("#smtp-test-text")).containsText("noreply@a.example")
            assertThat(page.locator("#smtp-test-to")).hasValue("admin@example.org")
            page.locator("#smtp-test button[value=cancel]").click()
            assertThat(test).isFocused()
            assertEquals(false, page.evaluate("() => window.__sakCalls.some((call) => call.command === 'send_test_mail')"))

            test.click()
            page.locator("#smtp-test button[value=send]").click()
            val smtp =
                """{"host":"smtp.example.org","port":2525,"username":"mailer","password":"secret","starttls":false,"from":"noreply@a.example"}"""
            assertEquals(
                json("""{"smtp":$smtp,"name":"family","rootDomain":"a.example","to":"admin@example.org"}"""),
                page.call("send_test_mail"),
            )
            assertThat(page.locator("#create-smtp-status")).containsText("accepted the test e-mail")
            // the answer is one for the values before
            page.locator("#create-smtp-host").fill("smtp2.example.org")
            assertThat(page.locator("#create-smtp-status")).hasText("")
            page.locator("#create-smtp-host").fill("smtp.example.org")

            // the plan gets the same mail server
            page.locator("#create-password").fill("correct horse battery staple")
            page.locator("#create-password-repeat").fill("correct horse battery staple")
            plan.click()
            val deployment = page.call("plan_deployment").getValue("deployment").jsonObject
            assertEquals(json(smtp), deployment["smtp"])
            assertEquals(
                json(
                    """{"name":"family","location":"nbg1","dnsMode":"subdomain","rootDomain":"a.example","intent":"create",
                    "deleteData":false,"userMode":"multi","adminEmail":"admin@example.org"}""",
                ),
                JsonObject(deployment - setOf("smtp", "password", "passwordRepeat")),
            )
        }
    }

    @Test
    fun `a create has the values of the environment, the next one nothing of the one before`() {
        val defaults =
            """{"userMode":"multi","adminEmail":"admin@example.org","smtpHost":"smtp.example.org","smtpPort":"465",
            "smtpUsername":"mailer","smtpPassword":"secret","smtpStarttls":false,"smtpFrom":"sak@mail.example",
            "name":"family","password":"correct horse battery staple","location":"fsn1"}"""
        form(defaults = defaults) { page ->
            // the second time after everything was changed
            repeat(2) {
                page.create()
                assertThat(page.locator("#create-user-mode-multi")).isChecked()
                for ((field, value) in listOf(
                    "name" to "family",
                    "password" to "correct horse battery staple",
                    "password-repeat" to "correct horse battery staple",
                    "location" to "fsn1",
                    "root-domain" to "a.example",
                    "admin-email" to "admin@example.org",
                    "smtp-host" to "smtp.example.org",
                    "smtp-port" to "465",
                    "smtp-username" to "mailer",
                    "smtp-password" to "secret",
                    "smtp-from" to "sak@mail.example",
                )) {
                    assertThat(page.locator("#create-$field")).hasValue(value)
                }
                assertThat(page.locator("#create-smtp-starttls")).not().isChecked()
                assertThat(page.locator("#create-source")).isHidden()
                // a given sender does not follow the root domain
                page.locator("#create-root-domain").selectOption("b.example")
                assertThat(page.locator("#create-smtp-from")).hasValue("sak@mail.example")
                for (field in listOf("name", "password", "admin-email", "smtp-host", "smtp-username")) {
                    page.locator("#create-$field").fill("changed@example.org")
                }
                page.locator("#create-user-mode-single").check()
                page.locator("#create-cancel").click()
            }
        }
    }

    @Test
    fun `a deploy has the settings of the deployment, a default sender follows the root domain`() {
        for (sender in listOf("noreply@b.example", "sak@mail.example")) {
            val settings =
                """{"source":"running","dnsMode":"subdomain","rootDomain":"b.example","userMode":"multi",
                "adminEmail":"admin@example.org","smtp":{"host":"smtp.example.org","port":2525,"username":"mailer",
                "password":"secret","starttls":false,"from":"$sender"}}"""
            form(settings = settings) { page ->
                page.openDeployment()
                page.locator("#deployment-edit-config").click()
                assertThat(page.locator("#view-create")).isVisible()
                assertThat(page.locator("#create-source")).isVisible()
                assertThat(page.locator("#create-name")).hasValue("family")
                assertThat(page.locator("#create-name")).not().isEditable()
                assertThat(page.locator("#create-location")).hasValue("hel1")
                assertThat(page.locator("#create-location")).isDisabled()
                assertThat(page.locator("#create-root-domain")).hasValue("b.example")
                assertThat(page.locator("#create-dns-mode-domain")).isDisabled()
                assertThat(page.locator("#create-user-mode-multi")).isChecked()
                assertThat(page.locator("#create-admin-email")).hasValue("admin@example.org")
                assertThat(page.locator("#create-smtp-host")).hasValue("smtp.example.org")
                assertThat(page.locator("#create-smtp-port")).hasValue("2525")
                assertThat(page.locator("#create-smtp-username")).hasValue("mailer")
                assertThat(page.locator("#create-smtp-password")).hasValue("secret")
                assertThat(page.locator("#create-smtp-starttls")).not().isChecked()
                assertThat(page.locator("#create-smtp-from")).hasValue(sender)
                page.locator("#create-root-domain").selectOption("a.example")
                val follows = sender == "noreply@b.example"
                assertThat(page.locator("#create-smtp-from")).hasValue(if (follows) "noreply@a.example" else sender)
                // cancel goes back to the page of the deployment, which still has its password
                for (button in listOf("#deployment-edit-config", "#deployment-destroy")) {
                    page.locator("#create-cancel").click()
                    assertThat(page.locator("#view-deployment")).isVisible()
                    assertThat(page.locator("#view-create")).isHidden()
                    assertThat(page.locator("#deployment-edit-config")).isEnabled()
                    page.locator(button).click()
                    assertThat(page.locator("#view-create")).isVisible()
                    assertThat(page.locator("#create-name")).hasValue("family")
                    assertThat(page.locator("#create-password")).hasValue("correct horse battery staple")
                }
                page.locator("#create-cancel").click()
                page.locator("#deployment-back").click()

                // nothing of it stays in the form of a new one, whose cancel goes to the list
                page.create()
                page.locator("#create-cancel").click()
                assertThat(page.locator("#view-deployments")).isVisible()
                page.create()
                assertThat(page.locator("#create-source")).isHidden()
                assertThat(page.locator("#create-name")).hasValue("")
                assertThat(page.locator("#create-name")).isEditable()
                assertThat(page.locator("#create-smtp-host")).hasValue("")
                assertThat(page.locator("#create-smtp-from")).hasValue("noreply@a.example")
            }
        }
    }

    @Test
    fun `a destroy asks for nothing but the data volume and has no mail server`() {
        form(defaults = """{"userMode":"multi"}""") { page ->
            page.openDeployment()
            page.locator("#deployment-destroy").click()
            assertThat(page.locator("#view-create")).isVisible()
            for (hidden in listOf("password-group", "location-group", "root-domain-group", "dns-mode", "user-mode", "smtp", "admin-email-group")) {
                assertThat(page.locator("#create-$hidden")).isHidden()
            }
            assertThat(page.locator("#create-root-domain-note")).isHidden()
            assertThat(page.locator("#create-plan")).isEnabled()
            page.locator("#create-delete-data").check()
            assertThat(page.locator("#view-create.danger-zone")).hasCount(1)
            page.locator("#create-plan").click()
            val deployment = page.call("plan_deployment").getValue("deployment").jsonObject
            assertEquals(
                json("""{"name":"family","intent":"destroy","deleteData":true,"userMode":null,"smtp":null,"adminEmail":null}"""),
                JsonObject(deployment.filterKeys { it in setOf("name", "intent", "deleteData", "userMode", "smtp", "adminEmail") }),
            )
        }
    }
}
