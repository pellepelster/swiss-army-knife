package io.pelle.sak.e2e.window

import com.microsoft.playwright.Browser
import com.microsoft.playwright.Page
import com.microsoft.playwright.Playwright
import com.microsoft.playwright.assertions.PlaywrightAssertions.assertThat
import io.pelle.sak.e2e.util.WINDOW_FIXTURES
import io.pelle.sak.e2e.util.openWindow
import io.pelle.sak.e2e.util.window
import org.junit.jupiter.api.AfterAll
import org.junit.jupiter.api.BeforeAll
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestInstance
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import java.nio.file.Files

// the window of sakadmin applies the plan it showed, by its number, and asks first when the plan
// deletes or replaces something (SAKADMIN-10, SAKADMIN-15; DA-26, DA-27); what a deploy changes
// is counted by rust, not by the resource status (DA-30). `mise run backup:test:window`
@Tag("window")
@TestInstance(TestInstance.Lifecycle.PER_CLASS)
class SakadminPlanTest {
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

    @Test
    fun `a plan that deletes or replaces asks first, and the apply names the plan it showed`() {
        // the fixtures of the tour, the plan of the create one that replaces the server
        val fixtures = Json.parseToJsonElement(Files.readString(WINDOW_FIXTURES)).jsonObject
        val answers = JsonObject(fixtures.getValue("answers").jsonObject + ("plan_deployment" to JsonArray(listOf(fixtures.getValue("replacingPlan")))))
        val file = Files.createTempFile("sakadmin-replacing", ".json")
        Files.writeString(file, JsonObject(fixtures + ("answers" to answers)).toString())
        browser.window(fixtures = file).use { context ->
            val page = context.openWindow()
            page.locator("#providers-add").click()
            page.locator("#provider-types button").first().click()
            page.locator("#token-input").fill("kGq7XnL2cVb9WmR4tYp8sZ1aD6fH3jK5eQ0uI2oP7lN9xC4vB8mT1rE6yU3wA5sD")
            page.locator("#token-add").click()
            page.locator("#providers-next").click()
            page.locator("#deployments-create").click()
            page.locator("#create-name").fill("family")
            page.locator("#create-password").fill("correct horse battery staple")
            page.locator("#create-password-repeat").fill("correct horse battery staple")
            page.locator("#create-root-domain").selectOption("krawallbu.de")
            page.locator("#create-dns-mode-subdomain").check()
            page.locator("#create-user-mode-single").check()
            page.locator("#create-plan").click()
            assertThat(page.locator("#view-plan")).isVisible()

            // asked, with what goes; no is no apply
            page.locator("#plan-deploy").click()
            val dialog = page.locator("#confirm-dialog")
            assertThat(dialog).isVisible()
            assertThat(page.locator("#confirm-dialog-title")).hasText("Deploy family?")
            assertThat(page.locator("#confirm-dialog-message")).hasText("This plan deletes or replaces: server sak-family.")
            page.locator("#confirm-dialog-cancel").click()
            assertThat(dialog).isHidden()
            assertThat(page.locator("#view-plan")).isVisible()
            check(page.evaluate("() => window.__sakCalls.some((call) => call.command === 'apply_checked')") == false)

            // yes: the apply of the plan the page showed, by its number
            page.locator("#plan-deploy").click()
            page.locator("#confirm-dialog-submit").click()
            assertThat(page.locator("#view-run")).isVisible()
            page.waitForFunction("() => window.__sakCalls.some((call) => call.command === 'apply_checked')")
            val deploy = page.evaluate("() => JSON.stringify(window.__sakCalls.find((call) => call.command === 'apply_checked').args.deploy)").toString()
            check(deploy == """{"check":3,"force":false}""") { deploy }
        }

        // the server changed since: the same values are planned again, nothing is applied
        browser.window(fixtures = file).use { context ->
            context.addInitScript(failingApply("window.__sakErrors.changedSinceCheck"))
            val page = context.openWindow()
            page.locator("#providers-add").click()
            page.locator("#provider-types button").first().click()
            page.locator("#token-input").fill("kGq7XnL2cVb9WmR4tYp8sZ1aD6fH3jK5eQ0uI2oP7lN9xC4vB8mT1rE6yU3wA5sD")
            page.locator("#token-add").click()
            page.locator("#providers-next").click()
            page.locator("#deployments-create").click()
            page.locator("#create-name").fill("family")
            page.locator("#create-password").fill("correct horse battery staple")
            page.locator("#create-password-repeat").fill("correct horse battery staple")
            page.locator("#create-root-domain").selectOption("krawallbu.de")
            page.locator("#create-dns-mode-subdomain").check()
            page.locator("#create-user-mode-single").check()
            page.locator("#create-plan").click()
            page.locator("#plan-deploy").click()
            page.locator("#confirm-dialog-submit").click()
            page.locator("#run-again").click()
            assertThat(page.locator("#view-plan")).isVisible()
            assertThat(page.locator("#plan-name")).hasText("family")
            assertThat(page.locator("#confirm-dialog")).isHidden()
            check(page.calls("apply_checked") == 1 && page.calls("plan_deployment") == 2)
            val same = "() => new Set(window.__sakCalls.filter((c) => c.command === 'plan_deployment').map((c) => JSON.stringify(c.args))).size"
            check(page.evaluate(same) == 1)
        }
        Files.deleteIfExists(file)
    }

    // rust answers the first apply with `failure` (javascript), the next ones as the fixtures
    private fun failingApply(failure: String) =
        """
        (() => {
          const { invoke } = window.__TAURI__.core;
          let failed = false;
          window.__TAURI__.core.invoke = async (command, args) => {
            if (command !== 'apply_checked' || failed) return invoke(command, args);
            failed = true;
            window.__sakCalls.push({ command, args: {} });
            throw $failure;
          };
        })();
        """.trimIndent()

    private fun Page.calls(command: String) =
        (evaluate("command => window.__sakCalls.filter((call) => call.command === command).length", command) as Number).toInt()

    @Test
    fun `a deployment that changed since its check is checked again on its page and not deployed`() {
        checked("oldRecordPlan", failingApply("window.__sakErrors.changedSinceCheck")) { page ->
            page.locator("#deployment-deploy").click()
            if (page.locator("#confirm-dialog").isVisible) page.locator("#confirm-dialog-submit").click()
            assertThat(page.locator("#run-status")).containsText("changed since its plan was shown; nothing was changed.")
            page.locator("#run-again").click()
            assertThat(page.locator("#view-deployment")).isVisible()
            assertThat(page.locator("#deployment-deploy")).isEnabled()
            check(page.calls("check_deployment") == 2 && page.calls("apply_checked") == 1)
        }
    }

    @Test
    fun `a destroy that is planned again asks, also when it deletes nothing any more`() {
        checked("secondServerPlan", failingApply("window.__sakErrors.changedSinceCheck")) { page ->
            page.locator("#deployment-destroy").click()
            page.locator("#create-plan").click()
            // the plan of the fixtures deletes nothing, so the first one is not asked for
            val again = page.locator("#run-again")
            assertThat(again).isEnabled()
            check(page.calls("apply_checked") == 1)
            again.click()
            val dialog = page.locator("#confirm-dialog")
            assertThat(dialog).isVisible()
            check(page.calls("apply_checked") == 1 && page.calls("plan_deployment") == 2)
            // no: it stays as it was
            page.locator("#confirm-dialog-cancel").click()
            assertThat(again).isEnabled()
            assertThat(page.locator("#run-status")).containsText("changed since its plan was shown")
            check(page.calls("apply_checked") == 1)
            again.click()
            page.locator("#confirm-dialog-submit").click()
            page.waitForFunction("() => window.__sakCalls.filter((call) => call.command === 'apply_checked').length === 2")
            assertThat(again).isDisabled()
        }
    }

    @Test
    fun `any other failure of an apply has its text and offers no new check`() {
        for ((failure, said) in listOf(
            "window.__sakErrors.cancelled" to "cancelled",
            "window.__sakErrors.notChecked" to "This plan is no longer the newest one.",
            "window.__sakErrors.failed" to "the provider did not answer",
            "{ errors: [{ code: 'app.of_a_newer_one', message: 'A new message.' }] }" to "A new message.",
            "'invalid args for command'" to "invalid args for command",
            "new Error('a script failed')" to "a script failed",
            "{}" to "Something went wrong.",
        )) {
            checked("oldRecordPlan", failingApply(failure)) { page ->
                page.locator("#deployment-deploy").click()
                if (page.locator("#confirm-dialog").isVisible) page.locator("#confirm-dialog-submit").click()
                assertThat(page.locator("#run-status")).containsText(
                    said,
                    com.microsoft.playwright.assertions.LocatorAssertions.ContainsTextOptions().setIgnoreCase(true),
                )
                assertThat(page.locator("#run-status")).not().containsText("[object")
                assertThat(page.locator("#run-again")).isVisible()
                assertThat(page.locator("#run-again")).isDisabled()
            }
        }
    }

    @Test
    fun `an old dns record alone can be deployed`() {
        checked("oldRecordPlan") { page ->
            assertThat(page.locator("#deployment-deploy")).isEnabled()
            assertThat(page.locator("#view-deployment")).containsText("1 of its resources have changes.")
            assertThat(page.locator("#view-deployment")).not().containsText("Everything is up-to-date.")
        }
    }

    @Test
    fun `a second server alone is shown and is nothing to deploy`() {
        checked("secondServerPlan") { page ->
            assertThat(page.locator("#view-deployment")).containsText("Everything is up-to-date.")
            assertThat(page.locator("#deployment-deploy")).isDisabled()
            assertThat(page.locator("#view-deployment .resource-name", com.microsoft.playwright.Page.LocatorOptions().setHasText("-2"))).hasCount(1)
        }
    }

    // the page of the deployment of the fixtures, whose check answers the plan `plan` of them
    private fun checked(
        plan: String,
        script: String = "",
        test: (Page) -> Unit,
    ) {
        val fixtures = Json.parseToJsonElement(Files.readString(WINDOW_FIXTURES)).jsonObject
        val all = fixtures.getValue("answers").jsonObject
        val answers =
            JsonObject(
                all +
                    ("check_deployment" to JsonArray(listOf(fixtures.getValue(plan)))) +
                    // the deployment is there from the start
                    ("list_deployments" to JsonArray(listOf(all.getValue("list_deployments").jsonArray.last()))),
            )
        val file = Files.createTempFile("sakadmin-checked", ".json")
        Files.writeString(file, JsonObject(fixtures + ("answers" to answers)).toString())
        browser.window(fixtures = file).use { context ->
            if (script.isNotEmpty()) context.addInitScript(script)
            val page = context.openWindow()
            page.locator("#providers-add").click()
            page.locator("#provider-types button").first().click()
            page.locator("#token-input").fill("kGq7XnL2cVb9WmR4tYp8sZ1aD6fH3jK5eQ0uI2oP7lN9xC4vB8mT1rE6yU3wA5sD")
            page.locator("#token-add").click()
            page.locator("#providers-next").click()
            page.locator("#deployments .deployment-open").first().click()
            page.locator("#password-input").fill("correct horse battery staple")
            page.locator("#password-next").click()
            assertThat(page.locator("#view-deployment")).isVisible()
            // force deploy is there after the check
            assertThat(page.locator("#deployment-force")).isEnabled()
            test(page)
        }
        Files.deleteIfExists(file)
    }

    // the list with the deployments alpha and beta; each check of a password waits in __sakChecks
    // until the test answers it, `password` is the one of SAK_PASSWORD
    private fun passwords(
        password: String = "",
        test: (Page) -> Unit,
    ) {
        val all = Json.parseToJsonElement(Files.readString(WINDOW_FIXTURES)).jsonObject.getValue("answers").jsonObject
        val deployment = all.getValue("list_deployments").jsonArray.last().jsonArray.first()
        browser.window().use { context ->
            context.addInitScript(
                """
                (() => {
                  const { invoke } = window.__TAURI__.core;
                  const deployment = $deployment;
                  window.__sakChecks = [];
                  const answers = {
                    list_deployments: async () => ['alpha', 'beta'].map((name) => ({ ...deployment, name })),
                    deployment_defaults: async () => ({ ...(await invoke('deployment_defaults')), password: '$password' || null }),
                    // held once __sakSettings is an object
                    deployment_settings: (args) =>
                      window.__sakSettings
                        ? new Promise((resolve, reject) => Object.assign(window.__sakSettings, { reject, answer: () => invoke('deployment_settings', args).then(resolve) }))
                        : invoke('deployment_settings', args),
                    check_deployment_password: (args) =>
                      new Promise((resolve, reject) => window.__sakChecks.push({ asked: args.name + ' ' + args.password, resolve, reject })),
                  };
                  window.__TAURI__.core.invoke = (command, args) => (answers[command] ?? (() => invoke(command, args)))(args);
                })();
                """.trimIndent(),
            )
            val page = context.openWindow()
            page.locator("#providers-add").click()
            page.locator("#provider-types button").first().click()
            page.locator("#token-input").fill("kGq7XnL2cVb9WmR4tYp8sZ1aD6fH3jK5eQ0uI2oP7lN9xC4vB8mT1rE6yU3wA5sD")
            page.locator("#token-add").click()
            page.locator("#providers-next").click()
            assertThat(page.locator("#deployments .deployment-open")).hasCount(2)
            page.locator("#deployments .deployment-open").first().click()
            test(page)
        }
    }

    // the form opens with the first location then, not with the one asked for
    @Test
    fun `a wrong location of the environment is shown in the form, which still opens`() {
        for (error in listOf("SAK_LOCATION is hel2, which is not a location.", null)) {
            browser.window().use { context ->
                context.addInitScript(
                    """
                    (() => {
                      const { invoke } = window.__TAURI__.core;
                      window.__TAURI__.core.invoke = async (command, args) => {
                        const answer = await invoke(command, args);
                        if (command !== 'deployment_defaults') return answer;
                        return { ...answer, location: 'hel2', locationError: ${error?.let { "'$it'" }} };
                      };
                    })();
                    """.trimIndent(),
                )
                val page = context.openWindow()
                page.locator("#providers-add").click()
                page.locator("#provider-types button").first().click()
                page.locator("#token-input").fill("kGq7XnL2cVb9WmR4tYp8sZ1aD6fH3jK5eQ0uI2oP7lN9xC4vB8mT1rE6yU3wA5sD")
                page.locator("#token-add").click()
                page.locator("#providers-next").click()
                page.locator("#deployments-create").click()
                assertThat(page.locator("#view-create")).isVisible()
                assertThat(page.locator("#create-location")).hasValue("nbg1")
                assertThat(page.locator("#create-plan")).isEnabled()
                assertThat(page.locator("#create-status")).hasText(error ?: "")
            }
        }
    }

    private fun Page.checks() = evaluate("() => window.__sakChecks.map((check) => check.asked).join(', ')").toString()

    // longer than the page waits for the last key
    private fun Page.type(password: String) {
        locator("#password-input").fill(password)
        waitForTimeout(700.0)
    }

    // the form would open with single user, whatever the deployment has
    @Test
    fun `the config of a deployment is edited only once its settings are there`() {
        for (read in listOf(true, false)) {
            passwords { page ->
                page.evaluate("() => { window.__sakSettings = {}; }")
                page.type("the password")
                page.evaluate("() => window.__sakChecks[0].resolve(null)")
                page.locator("#password-next").click()
                assertThat(page.locator("#view-deployment")).isVisible()
                page.waitForFunction("() => window.__sakSettings.answer")
                val edit = page.locator("#deployment-edit-config")
                assertThat(edit).isVisible()
                assertThat(edit).isDisabled()
                if (read) {
                    page.evaluate("() => window.__sakSettings.answer()")
                    assertThat(edit).isEnabled()
                } else {
                    page.evaluate("() => window.__sakSettings.reject(window.__sakErrors.failed)")
                    assertThat(page.locator("#deployment-config-source")).containsText("the provider did not answer")
                    assertThat(edit).isDisabled()
                }
            }
        }
    }

    @Test
    fun `one password is checked at a time, then only the newest`() {
        passwords { page ->
            page.type("first")
            page.type("second")
            page.type("third")
            check(page.checks() == "alpha first") { page.checks() }
            page.evaluate("() => window.__sakChecks[0].resolve(null)")
            page.waitForFunction("() => window.__sakChecks.length === 2")
            check(page.checks() == "alpha first, alpha third") { page.checks() }
            // the answer for the first one is none for the third
            assertThat(page.locator("#password-next")).isDisabled()
            page.evaluate("() => window.__sakChecks[1].resolve(null)")
            assertThat(page.locator("#password-next")).isEnabled()
            assertThat(page.locator("#password-status")).hasText("The password is valid.")
        }
    }

    @Test
    fun `a late answer for one deployment opens no other, also with the same password`() {
        passwords { page ->
            page.type("the same")
            page.locator("#password-cancel").click()
            page.locator("#deployments .deployment-open").nth(1).click()
            assertThat(page.locator("#password-name")).hasText("beta")
            page.type("the same")
            page.evaluate("() => window.__sakChecks[0].resolve(null)")
            page.waitForFunction("() => window.__sakChecks.length === 2")
            check(page.checks() == "alpha the same, beta the same") { page.checks() }
            assertThat(page.locator("#password-next")).isDisabled()
            page.evaluate("() => window.__sakChecks[1].reject(window.__sakErrors.failed)")
            assertThat(page.locator("#password-status")).hasText("the provider did not answer")
            assertThat(page.locator("#password-next")).isDisabled()
        }
    }

    @Test
    fun `a late answer for a deployment that was left enables nothing on the empty field of another`() {
        passwords { page ->
            page.type("of alpha")
            page.locator("#password-cancel").click()
            page.locator("#deployments .deployment-open").nth(1).click()
            assertThat(page.locator("#password-name")).hasText("beta")
            page.evaluate("() => window.__sakChecks[0].resolve(null)")
            page.waitForTimeout(300.0)
            assertThat(page.locator("#password-next")).isDisabled()
            assertThat(page.locator("#password-status")).hasText("")
        }
    }

    @Test
    fun `the password of the environment is checked at once`() {
        passwords("of the environment") { page ->
            page.waitForFunction("() => window.__sakChecks.length === 1", null, Page.WaitForFunctionOptions().setTimeout(400.0))
            check(page.checks() == "alpha of the environment") { page.checks() }
            page.evaluate("() => window.__sakChecks[0].resolve(null)")
            assertThat(page.locator("#password-next")).isEnabled()
        }
    }

    @Test
    fun `closing the window while a SAK instance changes asks first, and only a yes quits`() {
        browser.window().use { context ->
            // the events of tauri: the listeners of the page, which the test calls as rust would
            context.addInitScript(
                "window.__sakListeners = {}; window.__TAURI__.event = { listen: async (name, listener) => { window.__sakListeners[name] = listener; } };",
            )
            val page = context.openWindow()
            // the window is up with its texts, as when a create runs
            assertThat(page.locator("#view-providers")).isVisible()
            // every view has the icon of the app before its title, and the footer is below them (DESKTOP-4)
            assertThat(page.locator(".view .page-title > img.app-icon")).hasCount(10)
            assertThat(page.locator("#view-providers .page-title > img.app-icon")).isVisible()
            assertThat(page.locator("footer.app-footer #update-button")).hasText("Check for updates")
            page.waitForFunction("() => window.__sakListeners['close-requested'] !== undefined")
            val quits = "() => window.__sakCalls.some((call) => call.command === 'quit_working')"
            page.evaluate("() => { window.__sakListeners['close-requested'](); }")
            assertThat(page.locator("#confirm-dialog-title")).hasText("Quit sakadmin?")
            assertThat(page.locator("#confirm-dialog-message")).containsText("Quitting stops it where it is")
            assertThat(page.locator("#confirm-dialog-cancel")).hasText("Keep running")
            page.locator("#confirm-dialog-cancel").click()
            assertThat(page.locator("#confirm-dialog")).isHidden()
            check(page.evaluate(quits) == false)
            page.evaluate("() => { window.__sakListeners['close-requested'](); }")
            page.locator("#confirm-dialog-submit").click()
            page.waitForFunction(quits)
        }
    }
}
