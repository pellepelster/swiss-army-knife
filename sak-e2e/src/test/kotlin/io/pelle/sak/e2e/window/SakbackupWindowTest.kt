package io.pelle.sak.e2e.window

import com.microsoft.playwright.Browser
import com.microsoft.playwright.Playwright
import com.microsoft.playwright.assertions.LocatorAssertions
import com.microsoft.playwright.assertions.PlaywrightAssertions.assertThat
import io.pelle.sak.e2e.util.BACKUP_UI
import io.pelle.sak.e2e.util.backupFixtures
import io.pelle.sak.e2e.util.openWindow
import io.pelle.sak.e2e.util.window
import org.junit.jupiter.api.AfterAll
import org.junit.jupiter.api.BeforeAll
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestInstance

// the window of sakbackup in chromium, rust replaced by the fixtures of gui/window_fixtures.rs: the
// checks at the start, the sign-in after them, the footer of the update. `mise run backup:test:window`
@Tag("window")
@TestInstance(TestInstance.Lifecycle.PER_CLASS)
class SakbackupWindowTest {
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
    fun `with restic found the splash screen shows its version and the sign-in follows`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("restic")).use { context ->
            val page = context.openWindow()
            val check = page.locator("#checks li")
            assertThat(check).hasCount(1)
            assertThat(check.locator(".check-name")).hasText("Find restic")
            assertThat(check.locator(".check-detail")).hasText("restic 0.16.4")
            // the sign-in replaces the splash screen once the checks passed
            assertThat(page.locator("#view-login")).isVisible()
            assertThat(page.locator("#view-splash")).isHidden()
            // the footer below every view
            // the version of the build: latest, or the one of the release on a tag
            assertThat(page.locator("#update-version")).hasText(java.util.regex.Pattern.compile("^sakbackup (latest|\\d+\\.\\d+\\.\\d+)$"))
            assertThat(page.locator("#update-button")).hasText("Check for updates")
            assertThat(page.locator(".app-footer")).isVisible()
        }
    }

    @Test
    fun `without restic the splash screen says so and only quit is left`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("no-restic")).use { context ->
            val page = context.openWindow()
            val check = page.locator("#checks li")
            assertThat(check).hasAttribute("data-state", "failed")
            assertThat(check.locator(".check-detail")).containsText("SAK Restic Backup needs restic")
            assertThat(page.locator("#splash-quit")).isEnabled()
            assertThat(page.locator("#splash-quit")).isFocused()
            assertThat(page.locator("#view-splash")).isVisible()
            assertThat(page.locator("#view-login")).hasCount(0)
            // the failure of the row is enough, no second text below the list
            assertThat(page.locator("#checks-error")).isHidden()
        }
    }

    @Test
    fun `a running backup logs its files as in a terminal, a path wider than the window wraps, and the log fills the page`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            val page = context.openWindow()
            // the run stays at its first event, a file with a very long path
            page.evaluate("() => { window.__sakHold = { run_backup: 1 }; }")
            page.locator("#nav button[data-page=plans]").click()
            page.locator("#plans-list button", com.microsoft.playwright.Page.LocatorOptions().setHasText("Back up now")).first().click()
            val log = page.locator("#run-log")
            val file = log.locator(".run-log-file").last()
            assertThat(file).isVisible()
            assertThat(file).containsText("a-file-with-a-long-name.sqlite")
            // a terminal: no marks before the lines, dark in light mode too
            assertThat(log).hasCSS("list-style-type", "none")
            assertThat(log).not().hasCSS("background-color", "rgba(0, 0, 0, 0)")
            assertThat(page.locator("#run-numbers")).containsText("40387 of 490015 files")
            // the numbers are not read out; the line of the start is gone once the backup runs
            assertThat(page.locator("#run-status")).hasText("")
            // the path wraps within the page, the page and its button stay in the window
            val width = page.evaluate("() => window.innerWidth").toString().toDouble()
            val run = page.locator(".run-page").boundingBox()!!
            check(run.x + run.width <= width) { "the run page ends at ${run.x + run.width} of $width" }
            check(log.evaluate("(l) => l.scrollWidth <= l.clientWidth") == true) { "the path does not wrap" }
            assertThat(page.locator("#run-close")).isInViewport()
            // the log takes the height that is left, down to the button
            val close = page.locator("#run-close").boundingBox()!!
            val box = log.boundingBox()!!
            check(close.y - (box.y + box.height) < 80) { "the log ends at ${box.y + box.height}, the button starts at ${close.y}" }
            page.screenshot(com.microsoft.playwright.Page.ScreenshotOptions().setPath(java.nio.file.Paths.get("build/sakbackup-run-long-path.png")))
        }
    }

    @Test
    fun `what a run skipped and a long failure scroll on their own and the button stays in the window`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.answering(
                """
                ({
                  run_backup: ({ onEvent }) => new Promise((resolve, reject) => {
                    window.__sakRun = {
                      skips: (message) => onEvent.onmessage({ kind: 'skipped', message }),
                      fail: (message) => reject({ errors: [{ code: 'app.failed', message }] }),
                    };
                  }),
                })
                """.trimIndent(),
            )
            val page = context.openWindow()
            page.backUp()
            page.waitForFunction("() => window.__sakRun")
            val list = page.locator("#run-log")
            // the log is there while the run goes on, also before its first line
            assertThat(list).isVisible()
            assertThat(list.locator("li")).hasCount(0)
            page.evaluate("() => { for (let i = 1; i <= 200; i++) window.__sakRun.skips('/home/anna/folder/' + i + '.key could not be read'); }")
            assertThat(list.locator("li")).hasCount(200)
            assertThat(list).hasAttribute("aria-label", "What restic does")
            // what was skipped is red
            assertThat(list.locator(".run-log-skipped")).hasCount(200)

            fun fits(what: String) {
                assertThat(page.locator("#run-close")).isInViewport(LocatorAssertions.IsInViewportOptions().setRatio(1.0))
                val over = "() => { const m = document.querySelector('.shell-main'); return m.scrollHeight - m.clientHeight; }"
                check(page.evaluate(over).toString().toInt() <= 1) { "$what: the page scrolls" }
            }
            fits("skipped")
            check(list.evaluate("(l) => l.scrollHeight > l.clientHeight") == true) { "the list does not scroll" }
            // it follows the newest one
            assertThat(list.locator("li").last()).isInViewport()
            page.screenshot(com.microsoft.playwright.Page.ScreenshotOptions().setPath(java.nio.file.Paths.get("build/sakbackup-run-skipped.png")))

            // with the keyboard to the first one, where another one does not move it
            list.focus()
            page.keyboard().press("Home")
            page.waitForFunction("() => document.getElementById('run-log').scrollTop === 0")
            page.evaluate("() => window.__sakRun.skips('/home/anna/one more.key')")
            assertThat(list.locator("li")).hasCount(201)
            check(list.evaluate("(l) => l.scrollTop") == 0) { "the list moved away from what is read" }

            // a failure with many lines, above the list
            page.evaluate("() => window.__sakRun.fail(Array.from({ length: 80 }, (_, i) => 'line ' + i).join('\\n'))")
            val status = page.locator("#run-status")
            assertThat(status).containsText("line 79")
            check(status.evaluate("(s) => s.scrollHeight > s.clientHeight") == true) { "the failure does not scroll" }
            // it looks like more than it shows, and scrolls with the keyboard
            assertThat(status).hasAttribute("tabindex", "0")
            assertThat(status).hasCSS("border-top-style", "solid")
            status.focus()
            page.keyboard().press("End")
            page.waitForFunction("() => { const s = document.getElementById('run-status'); return s.scrollTop + s.clientHeight >= s.scrollHeight - 1; }")
            assertThat(list).isVisible()
            fits("failed")
            page.screenshot(com.microsoft.playwright.Page.ScreenshotOptions().setPath(java.nio.file.Paths.get("build/sakbackup-run-failed.png")))

            // a short one is a line, no box; nothing of the run before is left
            page.locator("#run-close").click()
            page.backUp()
            assertThat(page.locator("#run-status")).hasText("Starting restic…")
            page.evaluate("() => window.__sakRun.fail('no space left')")
            assertThat(status).hasText("The backup failed: no space left")
            assertThat(status).not().hasAttribute("tabindex", "0")
            assertThat(status).hasCSS("border-top-style", "none")
            assertThat(list).isHidden()
        }
    }

    @Test
    fun `the plan that runs is striped up to its percent, the navigation shows that a run goes on`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            val page = context.openWindow()
            page.evaluate("() => { window.__sakHold = { run_backup: 1 }; }")
            val plans = page.locator("#nav button[data-page=plans]")
            plans.click()
            page.locator("#plans-list button", com.microsoft.playwright.Page.LocatorOptions().setHasText("Back up now")).first().click()
            assertThat(page.locator("#run-log .run-log-file").last()).isVisible()
            // back on the list while the run is held at 9%
            plans.click()
            val row = page.locator("#plans-list li").first()
            assertThat(row).hasClass(java.util.regex.Pattern.compile("\\brow-running\\b"))
            assertThat(row.locator(".row-percent")).hasText("9%")
            check(row.evaluate("(item) => item.style.getPropertyValue('--run-progress')") == "9%")
            assertThat(row.locator(".btn-running")).hasText("Show the run")
            assertThat(plans).hasAttribute("data-running", "")
            page.screenshot(com.microsoft.playwright.Page.ScreenshotOptions().setPath(java.nio.file.Paths.get("build/sakbackup-plan-running.png")))
            // the run goes on and ends: the row and the navigation are as before
            page.evaluate("() => window.__sakResume('run_backup')")
            assertThat(row).not().hasClass(java.util.regex.Pattern.compile("\\brow-running\\b"))
            assertThat(row.locator(".row-percent")).isHidden()
            assertThat(plans).not().hasAttribute("data-running", "")
            assertThat(row.locator("button", com.microsoft.playwright.Locator.LocatorOptions().setHasText("Back up now"))).isVisible()
        }
    }

    @Test
    fun `each repository shows what it takes on the instance, the list what they take together`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            val page = context.openWindow()
            page.locator("#nav button[data-page=repositories]").click()
            val sizes = page.locator("#repositories-list [data-testid=size]")
            assertThat(sizes).hasText(arrayOf("1.2 GiB", "512 MiB"))
            assertThat(sizes.first()).hasAttribute("title", "Takes 1.2 GiB on the SAK instance")
            assertThat(page.locator("#repositories-total")).hasText("Together they take 1.7 GiB on the SAK instance.")
            page.screenshot(com.microsoft.playwright.Page.ScreenshotOptions().setPath(java.nio.file.Paths.get("build/sakbackup-repositories.png")))
            // no date of creation any more
            assertThat(page.locator("#repositories-list")).not().containsText("Created")
        }
    }

    @Test
    fun `the repository of the snapshots is a dropdown with its arrow, by description`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            val page = context.openWindow()
            page.locator("#nav button[data-page=snapshots]").click()
            val select = page.locator("#snapshots-repository")
            assertThat(select.locator("option")).hasText(arrayOf("My Backups", "Photos"))
            check(select.evaluate("(element) => getComputedStyle(element).backgroundImage").toString().contains("svg")) { "the select has no arrow" }
            page.screenshot(com.microsoft.playwright.Page.ScreenshotOptions().setPath(java.nio.file.Paths.get("build/sakbackup-snapshots.png")))
        }
    }

    @Test
    fun `a repository shows by its description, the form shows the name the description gives`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            val page = context.openWindow()
            page.locator("#nav button[data-page=repositories]").click()
            assertThat(page.locator("#repositories-list .row-name")).hasText(arrayOf("My Backups", "Photos"))
            page.locator("button", com.microsoft.playwright.Page.LocatorOptions().setHasText("Create repository")).first().click()
            val description = page.locator("#repository-description")
            description.fill("Fotos & Videos 2024")
            assertThat(page.locator("#repository-name")).hasText("Name on the command line: fotos-videos-2024")
            description.fill("Größe über Café")
            assertThat(page.locator("#repository-name")).hasText("Name on the command line: groesse-ueber-cafe")
            // nothing to make a name of: said when the field is left, the button waits
            description.fill("!!!")
            assertThat(page.locator("#repository-name")).hasText("")
            description.blur()
            assertThat(page.locator("#repository-description-error")).hasText("The description needs a letter or a digit.")
            assertThat(page.locator("#repository-submit")).isDisabled()
        }
    }

    @Test
    fun `the excludes of a plan are edited in their dialog, with presets, and saved with the plan`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            val page = context.openWindow()
            page.locator("#nav button[data-page=plans]").click()
            page.locator("#plans-list .row-body").first().click()
            assertThat(page.locator("#plan-excludes-summary")).hasText("1 patterns")
            page.locator("#plan-excludes-edit").click()

            val dialog = page.locator("#excludes-dialog")
            assertThat(dialog).isVisible()
            assertThat(page.locator("#excludes-title")).hasText("What home leaves out")
            assertThat(page.locator("#excludes-text")).hasValue("node_modules")
            assertThat(page.locator("#excludes-count")).hasText("1 patterns")
            // a preset copies its lines under its name; then it is added
            val caches = page.locator("#excludes-presets button[data-preset=caches]")
            assertThat(caches).hasText("+ Caches and trash")
            caches.click()
            assertThat(page.locator("#excludes-text")).hasValue("node_modules\n\n### Caches and trash\n\$HOME/.cache\n\$HOME/.local/share/Trash\n\$HOME/.thumbnails\n\$HOME/.var/app/*/cache")
            assertThat(caches).isDisabled()
            assertThat(page.locator("#excludes-count")).hasText("5 patterns")
            page.locator("#excludes-caches").check()

            // a look at the dialog for who changes it, in build/ of sak-e2e
            page.screenshot(com.microsoft.playwright.Page.ScreenshotOptions().setPath(java.nio.file.Paths.get("build/sakbackup-excludes-dialog.png")))
            // every button of the dialog is in the window
            for (button in listOf("#excludes-import", "#excludes-cancel", "#excludes-done")) {
                page.locator(button).scrollIntoViewIfNeeded()
                assertThat(page.locator(button)).isInViewport()
            }
            page.locator("#excludes-done").scrollIntoViewIfNeeded()
            page.screenshot(com.microsoft.playwright.Page.ScreenshotOptions().setPath(java.nio.file.Paths.get("build/sakbackup-excludes-dialog-end.png")))

            // done: the form shows the new summary, save sends them with the plan
            page.locator("#excludes-done").click()
            assertThat(dialog).isHidden()
            assertThat(page.locator("#plan-excludes-summary")).hasText("5 patterns · cache folders left out")
            page.locator("#plan-submit").click()
            page.waitForFunction("() => window.__sakCalls.some((call) => call.command === 'update_plan')")
            val saved = page.evaluate("() => JSON.stringify(window.__sakCalls.find((call) => call.command === 'update_plan').args.plan)").toString()
            check(saved.contains("\"excludeCaches\":true") && saved.contains("### Caches and trash") && saved.contains("\"keepDaily\":7")) { saved }
        }
    }

    @Test
    fun `a plan that rust says is of another computer is neither saved nor deleted, and the page says why`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.answering(
                """
                {
                  update_plan: async () => { throw window.__sakErrors.notSaved; },
                  delete_plan: async () => { throw window.__sakErrors.notDeleted; },
                }
                """.trimIndent(),
            )
            val page = context.openWindow()
            page.locator("#nav button[data-page=plans]").click()
            page.locator("#plans-list .row-body").first().click()
            page.locator("#plan-submit").click()
            assertThat(page.locator("#page-plan")).containsText("You can only edit a plan of annas-server on that computer.")

            page.locator("#plan-cancel").click()
            page.locator("#plans-list li [aria-haspopup=menu]").first().click()
            page.locator("#plans-list [role=menuitem]", com.microsoft.playwright.Page.LocatorOptions().setHasText("Delete")).first().click()
            page.locator("#confirm-dialog-submit").click()
            assertThat(page.locator("#page-plans")).containsText("You can only delete a plan of annas-server on that computer.")
        }
    }

    // rust answers the calls of `command` with `failures` one after the other, then as the fixtures;
    // each is the name of an error that rust wrote (gui/errors.rs)
    private fun com.microsoft.playwright.BrowserContext.failing(
        command: String,
        vararg failures: String,
    ) = addInitScript(
        """
        (() => {
          const { invoke } = window.__TAURI__.core;
          const failures = [${failures.joinToString(",") { "window.__sakErrors.$it" }}];
          if (failures.includes(undefined)) throw new Error('an error rust did not write');
          window.__sakAsked = [];
          window.__TAURI__.core.invoke = async (command, args) => {
            if (command === '$command') {
              window.__sakAsked.push({ password: args.password, remember: args.remember, init: args.init });
              if (failures.length > 0) throw failures.shift();
            }
            return invoke(command, args);
          };
        })();
        """.trimIndent(),
    )

    private fun com.microsoft.playwright.Page.asked() = evaluate("() => JSON.stringify(window.__sakAsked)").toString()

    @Test
    fun `a password that is not kept starts nothing, the dialog says so and keeps the box as it was`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.failing("run_backup", "noPassword", "notStored", "notStoredUncertain")
            val page = context.openWindow()
            page.locator("#nav button[data-page=plans]").click()
            page.locator("#plans-list button", com.microsoft.playwright.Page.LocatorOptions().setHasText("Back up now")).first().click()
            val remember = page.locator("#password-dialog-remember")
            val error = page.locator("#password-dialog-error")
            // never ticked by itself
            assertThat(remember).not().isChecked()
            page.locator("#password-dialog-password").fill("secret")
            remember.check()
            page.locator("#password-dialog-submit").click()

            assertThat(error).hasText("The password could not be saved safely, so nothing was started. Try again, or continue without remembering it.")
            // Enter alone must not give up what the user asked for; the password is typed again
            assertThat(remember).isChecked()
            assertThat(page.locator("#password-dialog-password")).hasValue("")
            page.locator("#password-dialog-password").fill("secret")
            page.locator("#password-dialog-submit").click()

            assertThat(error).containsText("The password remembered on this computer may have changed.")
            page.locator("#password-dialog-password").fill("secret")
            remember.uncheck()
            page.locator("#password-dialog-submit").click()
            assertThat(page.locator("#run-status")).containsText("Backed up")
            val asked = page.asked()
            check(
                asked ==
                    """[{"password":null,"remember":false,"init":false},{"password":"secret","remember":true,"init":false},""" +
                    """{"password":"secret","remember":true,"init":false},{"password":"secret","remember":false,"init":false}]""",
            ) { asked }
        }
    }

    @Test
    fun `a new repository whose password is not kept is created once and backs up nothing until it is`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.failing(
                "run_backup",
                "needsInit",
                "notStored",
                "notStoredCreated",
            )
            val page = context.openWindow()
            page.locator("#nav button[data-page=plans]").click()
            page.locator("#plans-list button", com.microsoft.playwright.Page.LocatorOptions().setHasText("Back up now")).first().click()
            val password = page.locator("#password-dialog-password")
            val repeat = page.locator("#password-dialog-repeat")
            password.fill("secret")
            repeat.fill("secret")
            page.locator("#password-dialog-remember").check()
            page.locator("#password-dialog-submit").click()

            // not created yet: still typed twice
            assertThat(page.locator("#password-dialog-error")).containsText("nothing was started")
            assertThat(repeat).isVisible()
            password.fill("secret")
            repeat.fill("secret")
            page.locator("#password-dialog-submit").click()

            // created: typed once, and it is not created again
            assertThat(page.locator("#password-dialog-error")).containsText("The repository was created")
            assertThat(page.locator("#password-dialog-error")).containsText("No backup was started.")
            assertThat(repeat).isHidden()
            assertThat(page.locator("#password-dialog-remember")).isChecked()
            password.fill("secret")
            page.locator("#password-dialog-submit").click()
            assertThat(page.locator("#run-status")).containsText("Backed up")
            val asked = page.asked()
            check(Regex("\"init\":(true|false)").findAll(asked).map { it.groupValues[1] }.toList() == listOf("false", "true", "true", "false")) { asked }
        }
    }

    @Test
    fun `with a keychain that can not be read a repository is created only after a yes`() {
        for (yes in listOf(false, true)) {
            browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
                context.failing("run_backup", "needsInitUnreadable", "otherNewPassword")
                val page = context.openWindow()
                page.locator("#nav button[data-page=plans]").click()
                page.locator("#plans-list button", com.microsoft.playwright.Page.LocatorOptions().setHasText("Back up now")).first().click()
                assertThat(page.locator("#confirm-dialog-message")).containsText("the keychain of this computer cannot be read")
                if (!yes) {
                    page.locator("#confirm-dialog-cancel").click()
                    assertThat(page.locator("#page-plans")).isVisible()
                    check(page.asked() == """[{"password":null,"remember":false,"init":false}]""") { page.asked() }
                } else {
                    page.locator("#confirm-dialog-submit").click()
                    page.locator("#password-dialog-password").fill("another")
                    page.locator("#password-dialog-repeat").fill("another")
                    page.locator("#password-dialog-submit").click()
                    // not the password of an earlier attempt
                    assertThat(page.locator("#password-dialog-error")).containsText("An earlier attempt to create this repository used another password.")
                }
            }
        }
    }

    // rust answers `answers` (javascript, by the command) instead of the fixtures
    private fun com.microsoft.playwright.BrowserContext.answering(answers: String) =
        addInitScript(
            """
            (() => {
              const { invoke } = window.__TAURI__.core;
              const answers = $answers;
              window.__TAURI__.core.invoke = async (command, args) => (answers[command] ? answers[command](args) : invoke(command, args));
            })();
            """.trimIndent(),
        )

    @Test
    fun `forget is there for a kept password and for a keychain that can not be read, which is said`() {
        for ((state, enabled) in listOf("none" to false, "kept" to true, "unavailable" to true)) {
            browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
                context.answering("{ password_kept: async () => '$state' }")
                val page = context.openWindow()
                page.locator("#nav button[data-page=repositories]").click()
                page.locator("#page-repositories li [aria-haspopup=menu]").first().click()
                val forget =
                    page
                        .locator("#page-repositories [role=menuitem]", com.microsoft.playwright.Page.LocatorOptions().setHasText("Forget the password"))
                        .first()
                if (enabled) assertThat(forget).isEnabled() else assertThat(forget).isDisabled()
                val unreadable = "The keychain of this computer cannot be read. A password may be remembered there."
                if (state == "unavailable") {
                    assertThat(page.locator("#page-repositories")).containsText(unreadable)
                } else {
                    assertThat(page.locator("#page-repositories")).not().containsText(unreadable)
                }
            }
        }
    }

    @Test
    fun `a deleted repository whose password is not forgotten says where it is and tries again`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.answering(
                """
                {
                  delete_repository: async () => ({ passwordForgotten: false, keychainEntry: 'io.pelle.sak.backup.repositories, https://api.example.org/restic/1/' }),
                  forget_password: (() => {
                    let calls = 0;
                    return async () => {
                      calls += 1;
                      if (calls === 1) throw window.__sakErrors.failed;
                      return null;
                    };
                  })(),
                }
                """.trimIndent(),
            )
            val page = context.openWindow()
            page.locator("#nav button[data-page=repositories]").click()
            page.locator("#page-repositories li [aria-haspopup=menu]").first().click()
            page
                .locator("#page-repositories [role=menuitem]", com.microsoft.playwright.Page.LocatorOptions().setHasText("Delete"))
                .first()
                .click()
            page.locator("#confirm-dialog-submit").click()

            val said = "is deleted, but its password may still be in the keychain of this computer: io.pelle.sak.backup.repositories, https://api.example.org/restic/1/"
            val again = page.locator("#repositories-forget-again")
            assertThat(page.locator("#page-repositories")).containsText(said)
            // the first try fails too: still said, and the button is there again
            again.click()
            assertThat(again).isFocused()
            assertThat(page.locator("#page-repositories")).containsText(said)
            again.click()
            assertThat(page.locator("#page-repositories")).containsText("This computer no longer remembers the password of My Backups.")
            assertThat(again).hasCount(0)
        }
    }

    @Test
    fun `a snapshot has the name of the plan rust says, not of one with its paths`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            // the plan home (3) and one with the same computer and paths; a snapshot of each, one of a
            // plan that is gone and one that is of none, all with these paths
            context.answering(
                """
                (() => {
                  const plan = (id, name) => ({ id, name, repositoryId: 1, host: 'annas-laptop', machine: '0123456789abcdef0123456789abcdef', paths: ['/home/anna'] });
                  const snapshot = (shortId, planId) => ({
                    id: shortId.repeat(8), shortId, time: '2026-11-30T10:00:00+01:00', hostname: 'annas-laptop',
                    paths: ['/home/anna'], tags: [], summary: null, planId,
                  });
                  return {
                    plans: async () => [plan(3, 'home'), plan(4, 'twin')],
                    snapshots: async () => ({
                      initialized: true,
                      snapshots: [snapshot('aaaaaaaa', 4), snapshot('bbbbbbbb', 3), snapshot('cccccccc', 9), snapshot('dddddddd', null)],
                    }),
                  };
                })()
                """.trimIndent(),
            )
            val page = context.openWindow()
            page.locator("#nav button[data-page=snapshots]").click()
            page.locator("#snapshots-submit").click()
            val rows = page.locator("#snapshots-list > li")
            assertThat(rows).hasCount(4)
            for ((index, named) in listOf("twin", "home", null, null).withIndex()) {
                for (name in listOf("home", "twin")) {
                    val badge = rows.nth(index).getByText(name, com.microsoft.playwright.Locator.GetByTextOptions().setExact(true))
                    assertThat(badge).hasCount(if (name == named) 1 else 0)
                }
            }
        }
    }

    private fun com.microsoft.playwright.Page.backUp() {
        locator("#nav button[data-page=plans]").click()
        locator("#plans-list button", com.microsoft.playwright.Page.LocatorOptions().setHasText("Back up now")).first().click()
    }

    @Test
    fun `whatever a backup fails with has a text, with what failed unless it says all by itself`() {
        for ((thrown, said) in listOf(
            "window.__sakErrors.failed" to "The backup failed: no space left",
            "window.__sakErrors.locked" to "The repository is locked by another restic (PID 7 on laptop).",
            "window.__sakErrors.repositoryMissing" to "The SAK instance has no data of My Backups, but",
            "window.__sakErrors.refused" to "The backup failed: The name is taken. The host is wrong.",
            // a code the page does not know
            "{ errors: [{ code: 'app.of_a_newer_one', message: 'A new message.' }] }" to "A new message.",
            // tauri itself rejects with a text, a script can throw anything
            "'invalid args for command'" to "The backup failed: invalid args for command",
            "new Error('a script failed')" to "The backup failed: a script failed",
            "{}" to "The backup failed: Something went wrong.",
            "{ errors: [] }" to "The backup failed: Something went wrong.",
            "null" to "The backup failed: Something went wrong.",
        )) {
            browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
                context.answering("{ run_backup: async () => { throw $thrown; } }")
                val page = context.openWindow()
                page.backUp()
                val status = page.locator("#run-status")
                // at its start, so a text that is complete has nothing before it
                assertThat(status).containsText(said)
                check(status.innerText().startsWith(said)) { status.innerText() }
                assertThat(status).not().containsText("[object")
            }
        }
    }

    @Test
    fun `an error of the instance shows at its field and the others above the buttons`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.answering("{ update_plan: async () => { throw window.__sakErrors.refused; } }")
            val page = context.openWindow()
            page.locator("#nav button[data-page=plans]").click()
            page.locator("#plans-list .row-body").first().click()
            page.locator("#plan-submit").click()
            assertThat(page.locator("#plan-name-error")).hasText("The name is taken.")
            assertThat(page.locator("#page-plan")).containsText("Could not save: The host is wrong.")
        }
    }

    @Test
    fun `a wrong password is asked again with the box as it was`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.failing("run_backup", "wrongKeptPassword", "wrongPassword")
            val page = context.openWindow()
            page.backUp()
            val error = page.locator("#password-dialog-error")
            assertThat(error).containsText("The repository refused the remembered password.")
            page.locator("#password-dialog-password").fill("wrong")
            page.locator("#password-dialog-remember").check()
            page.locator("#password-dialog-submit").click()
            assertThat(error).hasText("This is not the password of the repository.")
            assertThat(page.locator("#password-dialog-remember")).isChecked()
        }
    }

    @Test
    fun `a backup whose older snapshots stay is done and says why they stay`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.answering(
                """
                ({
                  run_backup: async () => ({
                    filesNew: 2, filesChanged: 0, filesUnmodified: 0, dataAdded: 0, snapshotId: 'f7df', empty: false, removed: 0,
                    expireFailed: window.__sakErrors.locked,
                  }),
                })
                """.trimIndent(),
            )
            val page = context.openWindow()
            page.backUp()
            assertThat(page.locator("#run-status")).containsText("Backed up")
            assertThat(page.locator("#run-status")).containsText("the older snapshots could not be deleted")
            assertThat(page.locator("#run-status")).containsText("PID 7 on laptop")
            assertThat(page.locator("#run-close")).hasText("Back")
        }
    }

    @Test
    fun `a backup whose expiry was cancelled is done, not cancelled`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.answering(
                """
                ({
                  run_backup: async () => ({
                    filesNew: 2, filesChanged: 0, filesUnmodified: 0, dataAdded: 0, snapshotId: 'f7df', empty: false, removed: 0,
                    expireFailed: { errors: [{ code: 'app.cancelled', message: 'The backup was cancelled.' }] },
                  }),
                })
                """.trimIndent(),
            )
            val page = context.openWindow()
            page.backUp()
            assertThat(page.locator("#run-status")).containsText("The backup is done, but deleting the older snapshots was cancelled.")
            assertThat(page.locator("#run-status")).not().containsText("The backup was cancelled.")
        }
    }

    @Test
    fun `a restore that fails in a later part says so with what it skipped until then`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.answering("({ restore_backup: async () => { throw window.__sakErrors.restoredPartly; } })")
            val page = context.openWindow()
            page.locator("#nav button[data-page=plans]").click()
            page.locator("#plans-list li [aria-haspopup=menu]").first().click()
            page.locator(
                "#plans-list li [role=menuitem]",
                com.microsoft.playwright.Page
                    .LocatorOptions()
                    .setHasText("Restore"),
            ).first().click()
            page.locator("#confirm-dialog-submit").click()
            assertThat(page.locator("#page-run")).isVisible()
            assertThat(page.locator("#run-status"))
                .hasText("The restore failed, but some files may already have been restored. no space left")
            assertThat(page.locator("#run-log li")).hasText("/home/anna/private.key: permission denied")
            assertThat(page.locator("#run-close")).hasText("Back")
        }
    }

    @Test
    fun `a late answer that the session is gone leaves a sign-in that waits for the browser`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.answering(
                """
                (() => {
                  const user = { username: 'admin', name: null, expiresAt: null, roles: ['user'] };
                  return {
                    restore_session: async () => user,
                    // the first page asks for them, its answer comes late
                    repositories: () => new Promise((resolve, reject) => { window.__sakLate ??= reject; }),
                    plans: async () => { throw window.__sakErrors.signedOut; },
                    login: () => new Promise((resolve) => { window.__sakSignIn = () => resolve(user); }),
                  };
                })()
                """.trimIndent(),
            )
            val page = context.openWindow()
            page.waitForFunction("() => window.__sakLate !== undefined")
            page.locator("#nav button[data-page=plans]").click()
            assertThat(page.locator("#view-login")).isVisible()
            page.locator("#login-submit").click()
            assertThat(page.locator("#login-cancel")).isVisible()
            val waiting = page.locator("#login-status").innerText()

            page.evaluate("() => window.__sakLate(window.__sakErrors.signedOut)")
            page.waitForTimeout(300.0)
            assertThat(page.locator("#login-cancel")).isVisible()
            assertThat(page.locator("#login-submit")).isDisabled()
            assertThat(page.locator("#login-status")).hasText(waiting)
            page.evaluate("() => window.__sakSignIn()")
            assertThat(page.locator("#view-shell")).isVisible()

            // the next time the session is gone the sign-in shows as ever
            page.locator("#nav button[data-page=plans]").click()
            assertThat(page.locator("#view-login")).isVisible()
            assertThat(page.locator("#login-submit")).isEnabled()
        }
    }

    private fun com.microsoft.playwright.Page.open(page: String) = locator("#nav button[data-page=$page]").click()

    // an entry of the menu of the first row of a list, also while its menu is closed
    private fun com.microsoft.playwright.Page.entry(
        list: String,
        label: String,
    ) = locator("$list li").first().locator("[role=menuitem]", com.microsoft.playwright.Locator.LocatorOptions().setHasText(label)).first()

    private fun com.microsoft.playwright.Page.choose(
        list: String,
        label: String,
    ) {
        locator("$list li [aria-haspopup=menu]").first().click()
        entry(list, label).click()
    }

    private val changes =
        """
        (() => {
          const { invoke } = window.__TAURI__.core;
          const held = (name) => (args) => new Promise((resolve, reject) => { window[name] = { resolve, reject, args }; });
          const snapshot = (id) => ({
            id: id.repeat(64), shortId: id.repeat(8), time: '2026-11-23T08:00:00Z', hostname: 'annas-laptop', paths: ['/home/anna'], planId: 3, summary: null,
          });
          return {
            run_backup: held('__sakBackup'),
            delete_snapshot: held('__sakDelete'),
            delete_repository: held('__sakDeleteRepository'),
            snapshots: async () => ({ initialized: true, snapshots: [snapshot('a'), snapshot('b')] }),
          };
        })()
        """.trimIndent()

    @Test
    fun `the rows of each page follow a run and a delete, until they end`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.answering(changes)
            val page = context.openWindow()
            page.backUp()
            page.waitForFunction("() => window.__sakBackup !== undefined")
            page.open("repositories")
            val deleteRepository = page.entry("#repositories-list", "Delete")
            assertThat(deleteRepository).isDisabled()
            assertThat(deleteRepository).hasAttribute("title", "A backup, a restore or a deletion is running.")
            // it ends while the page shows
            page.evaluate(
                """
                () => window.__sakBackup.resolve({
                  filesNew: 0, filesChanged: 0, filesUnmodified: 0, dataAdded: 0, snapshotId: 'f7df', empty: false, removed: 0, expireFailed: null,
                })
                """.trimIndent(),
            )
            assertThat(deleteRepository).isEnabled()
            assertThat(deleteRepository).hasAttribute("title", "")

            // the delete of a snapshot counts as a run
            page.open("snapshots")
            page.locator("#snapshots-submit").click()
            page.choose("#snapshots-list", "Delete")
            page.locator("#confirm-dialog-submit").click()
            page.waitForFunction("() => window.__sakDelete !== undefined")
            assertThat(page.entry("#snapshots-list", "Delete")).isDisabled()
            page.open("repositories")
            assertThat(page.entry("#repositories-list", "Delete")).isDisabled()
            page.open("plans")
            val run = page.locator("#plans-list li .row-actions button").first()
            assertThat(run).isDisabled()
            assertThat(run).hasText("Back up now")
            assertThat(page.locator("#plans-list .row-running")).hasCount(0)
            page.evaluate("() => window.__sakDelete.reject({ errors: [{ code: 'app.failed', message: 'no answer' }] })")
            assertThat(run).isEnabled()
        }
    }

    @Test
    fun `the error of an action of a row is in the row until its next action`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.answering(changes)
            val page = context.openWindow()
            page.open("repositories")
            assertThat(page.locator("#repositories-list .row-card")).hasCount(2)
            val height = page.locator("#repositories-list .row-card").first().boundingBox()!!.height
            for (message in listOf("first", "second")) {
                page.choose("#repositories-list", "Delete")
                page.locator("#confirm-dialog-submit").click()
                page.waitForFunction("() => window.__sakDeleteRepository !== undefined")
                assertThat(page.locator("#repositories-list .row-error").first()).hasText("")
                page.evaluate("message => { window.__sakDeleteRepository.reject({ errors: [{ code: 'app.failed', message }] }); window.__sakDeleteRepository = undefined; }", message)
                assertThat(page.locator("#repositories-list .row-error").first()).containsText(message)
                assertThat(page.locator("#repositories-list .row-error").last()).hasText("")
                assertThat(page.locator("#repositories-status")).hasText("")
            }
            // below the row, which is as high as before otherwise
            val row = page.locator("#repositories-list .row-card").first()
            val body = row.locator(".row-body").boundingBox()!!
            val error = row.locator(".row-error").boundingBox()!!
            check(error.y >= body.y + body.height - 1 && error.width > body.width) { "$body $error" }
            check(kotlin.math.abs(page.locator("#repositories-list .row-card").last().boundingBox()!!.height - height) < 1) { "another height" }

            page.open("snapshots")
            page.locator("#snapshots-submit").click()
            page.choose("#snapshots-list", "Delete")
            page.locator("#confirm-dialog-submit").click()
            page.waitForFunction("() => window.__sakDelete !== undefined")
            page.evaluate("() => window.__sakDelete.reject({ errors: [{ code: 'app.failed', message: 'no answer' }] })")
            assertThat(page.locator("#snapshots-list .row-error").first()).containsText("no answer")
            assertThat(page.locator("#snapshots-status")).hasText("")
        }
    }

    @Test
    fun `many skipped files are shown up to a limit with the number of the others`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.answering(
                """
                ({
                  run_backup: ({ onEvent }) => new Promise((resolve) => {
                    window.__sakSkip = (from, to) => { for (let n = from; n < to; n += 1) onEvent.onmessage({ kind: 'skipped', message: '/home/anna/' + n }); };
                    window.__sakDone = () => resolve({
                      filesNew: 0, filesChanged: 0, filesUnmodified: 0, dataAdded: 0, snapshotId: 'f7df', empty: false, removed: 0, expireFailed: null,
                    });
                  }),
                  // more than a call takes as arguments
                  restore_backup: async () => ({ skipped: Array.from({ length: 70000 }, (_, n) => '/home/anna/' + n) }),
                })
                """.trimIndent(),
            )
            val page = context.openWindow()
            page.backUp()
            page.waitForFunction("() => window.__sakSkip !== undefined")
            val lines = page.locator("#run-log li")
            page.evaluate("() => window.__sakSkip(0, 1000)")
            assertThat(lines).hasCount(1000)
            assertThat(lines.first()).containsText("/home/anna/0")
            assertThat(lines.last()).containsText("/home/anna/999")
            page.evaluate("() => window.__sakSkip(1000, 1500)")
            assertThat(lines).hasCount(1001)
            assertThat(lines.last()).hasText("and 500 more")
            page.evaluate("() => window.__sakSkip(1500, 1501)")
            assertThat(lines.last()).hasText("and 501 more")
            assertThat(lines).hasCount(1001)
            page.evaluate("() => window.__sakDone()")
            page.locator("#run-close").click()

            page.choose("#plans-list", "Restore")
            page.locator("#confirm-dialog-submit").click()
            assertThat(page.locator("#run-status")).containsText("70000")
            assertThat(lines).hasCount(1001)
            assertThat(lines.first()).hasText("/home/anna/0")
            assertThat(lines.last()).hasText("and 69000 more")
        }
    }

    @Test
    fun `how many snapshots stay is checked when a field is left, and no other field enables the save`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            val page = context.openWindow()
            page.open("plans")
            page.locator("#plans-list .row-body").first().click()
            val keep = page.locator("#plan-keep-last")
            val error = page.locator("#plan-keep-error")
            val save = page.locator("#plan-submit")
            keep.fill("5000")
            assertThat(error).hasText("")
            assertThat(save).isEnabled()
            keep.blur()
            assertThat(error).not().hasText("")
            assertThat(save).isDisabled()
            page.locator("#plan-name").fill("other")
            page.locator("#plan-name").blur()
            assertThat(save).isDisabled()
            keep.fill("5")
            assertThat(error).hasText("")
            assertThat(save).isEnabled()
            keep.blur()
            assertThat(error).hasText("")
            assertThat(save).isEnabled()
        }
    }

    @Test
    fun `the excludes of a plan of another computer have a disabled cancel that says why`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.answering(
                """
                (() => {
                  const { invoke } = window.__TAURI__.core;
                  return { plans: async () => (await invoke('plans')).map((plan, at) => ({ ...plan, host: 'annas-server', machine: 'fedcba9876543210fedcba9876543210' })) };
                })()
                """.trimIndent(),
            )
            val page = context.openWindow()
            page.open("plans")
            page.locator("#plans-list .row-body").first().click()
            page.locator("#plan-excludes-edit").click()
            val cancel = page.locator("#excludes-cancel")
            assertThat(cancel).isVisible()
            assertThat(cancel).isDisabled()
            assertThat(cancel).hasAttribute("title", "This plan can only be changed on its own computer.")
            page.locator("#excludes-done").click()
            assertThat(page.locator("#excludes-dialog")).isHidden()
        }
    }

    @Test
    fun `a list that answers after another page was shown changes nothing there (AR-4)`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            // the first answer of the plans comes when the test says so, the ones after it at once
            context.answering(
                """
                (() => {
                  const { invoke } = window.__TAURI__.core;
                  let calls = 0;
                  return {
                    plans: () => {
                      calls += 1;
                      if (calls > 1) return invoke('plans');
                      return new Promise((resolve) => { window.__sakLate = async () => resolve(await invoke('plans')); });
                    },
                  };
                })()
                """.trimIndent(),
            )
            val page = context.openWindow()
            page.open("plans")
            page.waitForFunction("() => window.__sakLate")
            assertThat(page.locator("#plans-status")).hasText("Loading the plans…")
            // another page, then the late answer
            page.open("repositories")
            assertThat(page.locator("#page-repositories")).isVisible()
            page.evaluate("() => window.__sakLate()")
            page.waitForTimeout(300.0)
            assertThat(page.locator("#plans-list > li")).hasCount(0)
            assertThat(page.locator("#plans-status")).hasText("Loading the plans…")
            // a visit of its own loads the list again
            page.open("plans")
            assertThat(page.locator("#plans-list > li")).hasCount(1)
        }
    }

    @Test
    fun `a plan of another computer of the same host name says so and is not changed here`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            // the plan home of another machine, whose host name is the one of this computer (BK-12)
            context.answering(
                """
                (() => {
                  const { invoke } = window.__TAURI__.core;
                  return { plans: async () => (await invoke('plans')).map((plan) => ({ ...plan, machine: 'fedcba9876543210fedcba9876543210' })) };
                })()
                """.trimIndent(),
            )
            val page = context.openWindow()
            page.open("plans")
            val row = page.locator("#plans-list > li").first()
            assertThat(row).containsText("Another computer named annas-laptop")
            assertThat(row.locator(".row-actions > button").first()).isDisabled()
            row.locator(".row-body").click()
            assertThat(page.locator("#plan-submit")).isDisabled()
            assertThat(page.locator("#plan-name")).isDisabled()
        }
    }

    // a sign-out that waits until the test answers it (__sakOut), the first page has an answer that
    // comes late; `answers` are more answers of rust
    private fun signOut(
        answers: String = "",
        test: (com.microsoft.playwright.Page) -> Unit,
    ) = browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
        context.answering(
            """
            (() => {
              const { invoke } = window.__TAURI__.core;
              const error = (message) => ({ errors: [{ code: 'app.sign_out_failed', message }] });
              window.__sakOuts = [];
              return {
                repositories: () => new Promise((resolve, reject) => { window.__sakLate ??= reject; }),
                known_instances: async () => ['https://example.org'],
                logout: () => new Promise((resolve, reject) => {
                  window.__sakOuts.push({ done: () => resolve(null), fail: (message) => reject(error(message)) });
                }),
                $answers
              };
            })()
            """.trimIndent(),
        )
        val page = context.openWindow()
        page.waitForFunction("() => window.__sakLate !== undefined")
        page.locator("#user-menu-toggle").click()
        page.locator("#sign-out").click()
        page.waitForFunction("() => window.__sakOuts.length === 1")
        test(page)
    }

    private fun com.microsoft.playwright.Page.answerSignOut(
        number: Int,
        answer: String,
    ) {
        waitForFunction("number => window.__sakOuts.length === number", number)
        evaluate("() => { window.__sakOuts.at(-1).$answer; }")
    }

    @Test
    fun `a sign-out that may leave the sign-in in the keychain says so and can be tried again`() {
        signOut { page ->
            // at once, the keychain can take a while
            assertThat(page.locator("#view-login")).isVisible()
            assertThat(page.locator("#login-status")).hasText("Signing out…")
            assertThat(page.locator("#login-submit")).isDisabled()
            assertThat(page.locator("#login-cancel")).isHidden()
            // a late answer of the session before changes nothing of it
            page.evaluate("() => window.__sakLate(window.__sakErrors.signedOut)")
            page.waitForTimeout(300.0)
            assertThat(page.locator("#login-status")).hasText("Signing out…")
            assertThat(page.locator("#login-submit")).isDisabled()

            page.answerSignOut(1, "fail('It did not answer.')")
            assertThat(page.locator("#confirm-dialog")).isVisible()
            assertThat(page.locator("#confirm-dialog-message")).hasText("It did not answer.")
            assertThat(page.locator("#confirm-dialog-submit")).hasText("Try again")
            page.locator("#confirm-dialog-submit").click()
            assertThat(page.locator("#login-status")).hasText("Signing out…")
            page.answerSignOut(2, "done()")
            assertThat(page.locator("#login-submit")).isEnabled()
            assertThat(page.locator("#login-status")).hasText("")
            assertThat(page.locator("#confirm-dialog")).isHidden()
        }
        // not now: what is left stays to be read, and a sign-in is possible
        signOut { page ->
            page.answerSignOut(1, "fail('It did not answer.')")
            page.locator("#confirm-dialog-cancel").click()
            assertThat(page.locator("#confirm-dialog")).isHidden()
            assertThat(page.locator("#login-status")).hasText("It did not answer.")
            assertThat(page.locator("#login-submit")).isEnabled()
            assertThat(page.locator("#login-address")).hasValue("https://example.org")
            assertThat(page.locator("#login-submit")).hasCount(1)
        }
    }

    @Test
    fun `a sign-out is made also when the sign-in screen can not show`() {
        signOut("known_instances: async () => { throw new Error('broken'); },") { page ->
            page.answerSignOut(1, "done()")
        }
    }

    @Test
    fun `a cancelled sign-in that may be in the keychain offers to remove it`() {
        signOut("login: async () => { throw { errors: [{ code: 'app.sign_out_failed', message: 'It may still be there.' }] }; },") { page ->
            page.answerSignOut(1, "done()")
            assertThat(page.locator("#login-submit")).isEnabled()
            page.locator("#login-submit").click()
            assertThat(page.locator("#confirm-dialog-message")).hasText("It may still be there.")
            page.locator("#confirm-dialog-submit").click()
            page.answerSignOut(2, "done()")
            assertThat(page.locator("#login-status")).hasText("")
            assertThat(page.locator("#login-submit")).isEnabled()
        }
    }

    @Test
    fun `a sign-in that is still in the keychain can be removed on the sign-in screen, else the button says why not`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.answering(
                """
                (() => {
                  window.__sakKept = true;
                  window.__sakOuts = [];
                  return {
                    restore_session: async () => { throw { errors: [{ code: 'app.session_not_restored', message: 'It does not answer.' }] }; },
                    known_instances: async () => ['https://example.org'],
                    sign_in_kept: async () => window.__sakKept,
                    login: () => new Promise((resolve, reject) => { window.__sakCancel = () => reject({ errors: [{ code: 'app.login_failed', message: 'Cancelled.' }] }); }),
                    logout: () => new Promise((resolve, reject) => {
                      window.__sakOuts.push({
                        done: () => { window.__sakKept = false; resolve(null); },
                        fail: (message) => reject({ errors: [{ code: 'app.sign_out_failed', message }] }),
                      });
                    }),
                  };
                })()
                """.trimIndent(),
            )
            val page = context.openWindow()
            val remove = page.locator("#login-remove")
            assertThat(page.locator("#login-status")).hasText("It does not answer.")
            assertThat(remove).isEnabled()
            assertThat(remove).hasAttribute("title", "")

            // not while a sign-in waits for the browser
            page.locator("#login-submit").click()
            assertThat(page.locator("#login-cancel")).isVisible()
            assertThat(remove).isVisible()
            assertThat(remove).isDisabled()
            // in english, then with the german texts, which are longer
            val fits = { texts: List<String> ->
                page.evaluate(
                    """
                    (texts) => {
                      const shown = document.querySelectorAll('.login-form .form-buttons button');
                      texts.forEach((text, at) => { shown[at].textContent = text; });
                      const form = document.querySelector('.login-form').getBoundingClientRect();
                      const buttons = [...document.querySelectorAll('.login-form .form-buttons button')].map((button) => button.getBoundingClientRect());
                      return buttons.length === 3 && buttons.every((each) => each.left >= form.left - 1 && each.right <= form.right + 1 && each.top === buttons[0].top && each.height === buttons[0].height);
                    }
                    """.trimIndent(),
                    texts,
                )
            }
            for (texts in listOf(emptyList(), listOf("Anmeldung entfernen", "Abbrechen", "Anmelden"))) {
                org.junit.jupiter.api.Assertions
                    .assertEquals(true, fits(texts), "the three buttons fit in one line: $texts")
            }
            page.evaluate("() => window.__sakCancel()")
            assertThat(page.locator("#login-status")).hasText("Cancelled.")
            assertThat(remove).isEnabled()

            // a failure can be tried again, now or later
            remove.click()
            assertThat(page.locator("#login-status")).hasText("Removing the sign-in…")
            assertThat(remove).isDisabled()
            assertThat(page.locator("#login-submit")).isDisabled()
            page.answerSignOut(1, "fail('It did not answer.')")
            page.locator("#confirm-dialog-cancel").click()
            assertThat(page.locator("#login-status")).hasText("It did not answer.")
            assertThat(remove).isEnabled()
            remove.click()
            page.answerSignOut(2, "done()")
            assertThat(page.locator("#login-status")).hasText("The sign-in was removed.")
            assertThat(remove).isVisible()
            assertThat(remove).isDisabled()
            assertThat(remove).hasAttribute("title", "The app knows of no sign-in in the keychain.")
            assertThat(page.locator("#login-submit")).isEnabled()
            assertThat(page.locator("#login-address")).isFocused()
        }
    }

    private data class SignIn(
        val user: String,
        val address: String,
        val same: Boolean,
    )

    // the one of the run, another user, and the admin of another instance; all have the plan 3
    private val signIns =
        listOf(
            SignIn("admin", "https://example.org", true),
            SignIn("berta@example.org", "https://example.org", false),
            SignIn("admin", "https://other.example.org", false),
        )

    // a backup that runs until the test ends it (__sakRun), with the file it reads, and a session
    // that ends once __sakExpired is set; then the sign-in of `next`
    private fun runOf(
        next: SignIn,
        test: (com.microsoft.playwright.Page) -> Unit,
    ) = browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
        context.answering(
            """
            (() => {
              const { invoke } = window.__TAURI__.core;
              const user = (username) => ({ username, name: null, expiresAt: null, roles: ['user'] });
              let address = 'https://example.org';
              window.__sakRuns = 0;
              return {
                restore_session: async () => user('admin'),
                session_address: async () => address,
                known_instances: async () => [address],
                login: async () => { window.__sakExpired = false; address = '${next.address}'; return user('${next.user}'); },
                repositories: async () => {
                  if (window.__sakExpired) throw window.__sakErrors.signedOut;
                  return invoke('repositories');
                },
                run_backup: ({ onEvent }) => new Promise((resolve, reject) => {
                  window.__sakRuns += 1;
                  window.__sakRun = {
                    done: () => resolve({
                      filesNew: 2, filesChanged: 0, filesUnmodified: 0, dataAdded: 0, snapshotId: 'f7df', empty: false, removed: 0, expireFailed: null,
                    }),
                    fail: (name) => reject(window.__sakErrors[name]),
                    reads: (file) => onEvent.onmessage({
                      kind: 'progress', percent: 50, files_done: 1, total_files: 2, bytes_done: 1, total_bytes: 2,
                      bytes_per_second: null, seconds_remaining: null, current_file: file,
                    }),
                    skips: (message) => onEvent.onmessage({ kind: 'skipped', message }),
                  };
                }),
              };
            })()
            """.trimIndent(),
        )
        val page = context.openWindow()
        page.backUp()
        page.evaluate("() => { window.__sakRun.reads('/home/anna/private.txt'); window.__sakRun.skips('/home/anna/private.key'); }")
        assertThat(page.locator("#run-log .run-log-file").last()).containsText("private.txt")
        assertThat(page.locator("#run-log .run-log-skipped")).containsText("private.key")
        // no sign-out while it runs
        assertThat(page.locator("#sign-out")).isDisabled()
        assertThat(page.locator("#sign-out")).hasAttribute("title", "You can sign out when the backup or the restore is done.")
        page.evaluate("() => { window.__sakExpired = true; }")
        page.locator("#nav button[data-page=repositories]").click()
        assertThat(page.locator("#view-login")).isVisible()
        test(page)
    }

    private fun com.microsoft.playwright.Page.signIn() {
        locator("#login-submit").click()
        assertThat(locator("#view-shell")).isVisible()
    }

    @Test
    fun `a run that goes on is the one of its user only, not of another with a plan of the same id`() {
        for (next in signIns) {
            runOf(next) { page ->
                page.signIn()
                page.locator("#nav button[data-page=plans]").click()
                val row = page.locator("#plans-list > li").first()
                assertThat(row).isVisible()
                val start = row.locator(".row-actions > button").first()
                if (next.same) {
                    assertThat(page.locator("#plans-list .row-running")).hasCount(1)
                    assertThat(page.locator("#sign-out")).isDisabled()
                    start.click()
                    assertThat(page.locator("#page-run")).isVisible()
                    page.evaluate("() => window.__sakRun.reads('/home/anna/next.txt')")
                    assertThat(page.locator("#run-log .run-log-file").last()).containsText("next.txt")
                    page.evaluate("() => window.__sakRun.done()")
                    assertThat(page.locator("#run-status")).containsText("Backed up")
                    assertThat(page.locator("#sign-out")).isEnabled()
                } else {
                    assertThat(page.locator("#plans-list .row-running")).hasCount(0)
                    assertThat(row.locator(".row-percent")).isHidden()
                    // one run at a time, whoever's it is
                    assertThat(start).isDisabled()
                    assertThat(start).hasText("Back up now")
                    assertThat(page.locator("#sign-out")).isEnabled()
                    page.evaluate("() => { window.__sakRun.reads('/home/anna/private.txt'); window.__sakRun.skips('/home/anna/private.key'); }")
                    check(!page.content().contains("private")) { "the files of the other user are in the page" }
                    // the password of the other user is not asked for, and nothing runs again
                    page.evaluate("() => window.__sakRun.fail('wrongKeptPassword')")
                    assertThat(start).isEnabled()
                    assertThat(page.locator("#password-dialog")).isHidden()
                    assertThat(page.locator("#page-plans")).isVisible()
                    assertThat(page.locator("#run-status")).hasText("")
                    check(page.evaluate("() => window.__sakRuns") == 1)
                }
            }
        }
    }

    @Test
    fun `a run that ends while nobody is signed in shows how to its user only and asks nobody`() {
        for (next in signIns) {
            for ((end, said) in listOf(
                "done()" to "Backed up",
                "fail('wrongKeptPassword')" to "The repository refused the remembered password.",
                "fail('failed')" to "The backup failed: no space left",
            )) {
                runOf(next) { page ->
                    page.evaluate("() => window.__sakRun.$end")
                    page.waitForTimeout(200.0)
                    assertThat(page.locator("#password-dialog")).isHidden()
                    assertThat(page.locator("#view-login")).isVisible()
                    page.signIn()
                    if (next.same) {
                        assertThat(page.locator("#page-run")).isVisible()
                        assertThat(page.locator("#run-status")).containsText(said)
                    } else {
                        assertThat(page.locator("#page-repositories")).isVisible()
                        assertThat(page.locator("#run-status")).hasText("")
                        check(!page.content().contains("private")) { "the files of the other user are in the page" }
                    }
                    check(page.evaluate("() => window.__sakRuns") == 1)
                }
            }
        }
    }

    // rust answers `answers` (javascript, by the command) instead of the fixtures; each call, also one
    // that fails, is in window.__sakInvoked with its arguments
    private fun com.microsoft.playwright.BrowserContext.recording(answers: String) =
        addInitScript(
            """
            (() => {
              const { invoke, Channel } = window.__TAURI__.core;
              const answers = $answers;
              window.__sakInvoked = [];
              window.__TAURI__.core.invoke = async (command, args = {}) => {
                window.__sakInvoked.push({ command, args: JSON.parse(JSON.stringify(args, (key, value) => value instanceof Channel ? undefined : value)) });
                return answers[command] ? answers[command](args) : invoke(command, args);
              };
            })();
            """.trimIndent(),
        )

    // the calls of `command` with their arguments, as JSON
    private fun com.microsoft.playwright.Page.invoked(command: String) =
        evaluate("(command) => JSON.stringify(window.__sakInvoked.filter((call) => call.command === command).map((call) => call.args))", command).toString()

    // an answer that throws the errors of rust named in `failures` one after the other, then answers `then`
    private fun failingThen(
        vararg failures: String,
        then: String,
    ) = """
        (() => {
          const failures = [${failures.joinToString(",") { "'$it'" }}];
          return async () => {
            if (failures.length > 0) throw window.__sakErrors[failures.shift()];
            return $then;
          };
        })()
        """.trimIndent()

    private val restored = "({ skipped: [] })"

    @Test
    fun `a restore where the files were is asked first with its text, and a cancel restores nothing`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.recording("({ restore_backup: async () => $restored })")
            val page = context.openWindow()
            page.open("plans")
            page.choose("#plans-list", "Restore")
            val dialog = page.locator("#confirm-dialog")
            assertThat(dialog).isVisible()
            assertThat(page.locator("#confirm-dialog-title")).hasText("Restore")
            assertThat(page.locator("#confirm-dialog-message")).hasText(
                "The newest snapshot of home is written back where its files were: changed files get their content from the snapshot, " +
                    "missing ones come back, files added since stay.",
            )
            assertThat(page.locator("#confirm-dialog-submit")).hasText("Restore")
            assertThat(page.locator("#confirm-dialog-cancel")).hasText("Cancel")
            // the safe answer has the focus
            assertThat(page.locator("#confirm-dialog-cancel")).isFocused()

            page.locator("#confirm-dialog-cancel").click()
            assertThat(dialog).isHidden()
            assertThat(page.locator("#page-plans")).isVisible()
            page.waitForTimeout(200.0)
            check(page.invoked("restore_backup") == "[]") { page.invoked("restore_backup") }

            page.choose("#plans-list", "Restore")
            page.locator("#confirm-dialog-submit").click()
            assertThat(page.locator("#run-status")).hasText("Restored home where its files were.")
            check(page.invoked("restore_backup") == """[{"id":3,"target":null,"password":null,"remember":false}]""") { page.invoked("restore_backup") }
        }
    }

    @Test
    fun `a restore to a folder asks for the folder only, and without a folder restores nothing`() {
        for (folder in listOf(null, "/home/anna/restored")) {
            browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
                val picked = if (folder == null) "null" else "'$folder'"
                context.recording("({ pick_folder: async () => $picked, restore_backup: async () => $restored })")
                val page = context.openWindow()
                page.open("plans")
                page.choose("#plans-list", "Restore to a folder…")
                page.waitForFunction("() => window.__sakInvoked.some((call) => call.command === 'pick_folder')")
                // the files where they were stay as they are: no question of the restore where they were
                assertThat(page.locator("#confirm-dialog")).hasCount(0)
                if (folder == null) {
                    page.waitForTimeout(200.0)
                    assertThat(page.locator("#page-plans")).isVisible()
                    check(page.invoked("restore_backup") == "[]") { page.invoked("restore_backup") }
                } else {
                    assertThat(page.locator("#run-status")).hasText("Restored home below $folder, each file with its full path.")
                    check(page.invoked("restore_backup") == """[{"id":3,"target":"$folder","password":null,"remember":false}]""") {
                        page.invoked("restore_backup")
                    }
                }
            }
        }
    }

    @Test
    fun `a restore that needs a password asks for it and restores with it, a cancel of the dialog restores nothing`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.recording("({ restore_backup: ${failingThen("noPassword", "wrongPassword", then = restored)} })")
            val page = context.openWindow()
            page.open("plans")
            page.choose("#plans-list", "Restore")
            page.locator("#confirm-dialog-submit").click()

            val dialog = page.locator("#password-dialog")
            assertThat(dialog).isVisible()
            assertThat(page.locator("#password-dialog-title")).hasText("Restore")
            assertThat(page.locator("#password-dialog-hint")).hasText("home")
            assertThat(page.locator("#password-dialog-submit")).hasText("Restore")
            assertThat(page.locator("#password-dialog-error")).hasText("")
            assertThat(page.locator("#password-dialog-repeat")).isHidden()
            page.locator("#password-dialog-password").fill("wrong")
            page.locator("#password-dialog-submit").click()
            // refused: asked again with why
            assertThat(page.locator("#password-dialog-error")).hasText("This is not the password of the repository.")
            assertThat(page.locator("#password-dialog-password")).hasValue("")
            page.locator("#password-dialog-password").fill("secret")
            page.locator("#password-dialog-remember").check()
            page.locator("#password-dialog-submit").click()
            assertThat(dialog).isHidden()
            assertThat(page.locator("#run-status")).hasText("Restored home where its files were.")
            check(
                page.invoked("restore_backup") ==
                    """[{"id":3,"target":null,"password":null,"remember":false},{"id":3,"target":null,"password":"wrong","remember":false},""" +
                    """{"id":3,"target":null,"password":"secret","remember":true}]""",
            ) { page.invoked("restore_backup") }
        }
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.recording("({ restore_backup: async () => { throw window.__sakErrors.noPassword; } })")
            val page = context.openWindow()
            page.open("plans")
            page.choose("#plans-list", "Restore")
            page.locator("#confirm-dialog-submit").click()
            page.locator("#password-dialog-password").fill("typed but not sent")
            page.locator("#password-dialog-cancel").click()
            assertThat(page.locator("#password-dialog")).isHidden()
            // back on the list, nothing said and nothing restored
            assertThat(page.locator("#page-plans")).isVisible()
            page.waitForTimeout(200.0)
            assertThat(page.locator("#run-status")).hasText("")
            check(page.invoked("restore_backup") == """[{"id":3,"target":null,"password":null,"remember":false}]""") { page.invoked("restore_backup") }
        }
    }

    // two snapshots of the plan home in My Backups
    private val twoSnapshots =
        """
        ({
          initialized: true,
          snapshots: ['a', 'b'].map((id) => ({
            id: id.repeat(64), shortId: id.repeat(8), time: '2026-11-23T08:00:00Z', hostname: 'annas-laptop', paths: ['/home/anna'], tags: [], planId: 3, summary: null,
          })),
        })
        """.trimIndent()

    @Test
    fun `snapshots that need a password are listed after the dialog, a cancel of the dialog lists nothing`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.recording("({ snapshots: ${failingThen("noPassword", "wrongPassword", then = twoSnapshots)} })")
            val page = context.openWindow()
            page.open("snapshots")
            page.locator("#snapshots-submit").click()

            val dialog = page.locator("#password-dialog")
            assertThat(dialog).isVisible()
            assertThat(page.locator("#password-dialog-title")).hasText("Show snapshots")
            assertThat(page.locator("#password-dialog-hint")).hasText("My Backups")
            assertThat(page.locator("#password-dialog-submit")).hasText("Show snapshots")
            page.locator("#password-dialog-password").fill("wrong")
            page.locator("#password-dialog-submit").click()
            assertThat(page.locator("#password-dialog-error")).hasText("This is not the password of the repository.")
            page.locator("#password-dialog-password").fill("secret")
            page.locator("#password-dialog-submit").click()
            assertThat(dialog).isHidden()
            assertThat(page.locator("#snapshots-list > li")).hasCount(2)
            check(
                page.invoked("snapshots") ==
                    """[{"repositoryId":1,"password":null,"remember":false},{"repositoryId":1,"password":"wrong","remember":false},""" +
                    """{"repositoryId":1,"password":"secret","remember":false}]""",
            ) { page.invoked("snapshots") }
        }
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.recording("({ snapshots: async () => { throw window.__sakErrors.noPassword; } })")
            val page = context.openWindow()
            page.open("snapshots")
            page.locator("#snapshots-submit").click()
            page.locator("#password-dialog-cancel").click()
            assertThat(page.locator("#password-dialog")).isHidden()
            assertThat(page.locator("#snapshots-submit")).isEnabled()
            page.waitForTimeout(200.0)
            assertThat(page.locator("#snapshots-status")).hasText("")
            assertThat(page.locator("#snapshots-list > li")).hasCount(0)
            check(page.invoked("snapshots") == """[{"repositoryId":1,"password":null,"remember":false}]""") { page.invoked("snapshots") }
        }
    }

    @Test
    fun `the delete of a snapshot is asked first with its time and repository, and a cancel deletes nothing`() {
        browser.window(ui = BACKUP_UI, fixtures = backupFixtures("excludes")).use { context ->
            context.recording(
                """
                ({
                  snapshots: async () => $twoSnapshots,
                  delete_snapshot: ${failingThen("noPassword", then = "null")},
                })
                """.trimIndent(),
            )
            val page = context.openWindow()
            page.open("snapshots")
            page.locator("#snapshots-submit").click()
            assertThat(page.locator("#snapshots-list > li")).hasCount(2)
            // the time as the row shows it, in the locale of the browser
            val time = page.evaluate("() => new Date('2026-11-23T08:00:00Z').toLocaleString()").toString()
            assertThat(page.locator("#snapshots-list > li").first()).containsText(time)

            page.choose("#snapshots-list", "Delete")
            val dialog = page.locator("#confirm-dialog")
            assertThat(dialog).isVisible()
            assertThat(page.locator("#confirm-dialog-title")).hasText("Delete the snapshot aaaaaaaa")
            assertThat(page.locator("#confirm-dialog-message")).hasText(
                "The snapshot of $time and the data no other snapshot needs are deleted from My Backups. This cannot be undone.",
            )
            assertThat(page.locator("#confirm-dialog-submit")).hasText("Delete")
            assertThat(page.locator("#confirm-dialog-submit")).hasClass(java.util.regex.Pattern.compile("\\bbtn-danger\\b"))
            assertThat(page.locator("#confirm-dialog-cancel")).isFocused()

            page.locator("#confirm-dialog-cancel").click()
            assertThat(dialog).isHidden()
            page.waitForTimeout(200.0)
            assertThat(page.locator("#snapshots-list > li")).hasCount(2)
            assertThat(page.locator("#snapshots-status")).hasText("")
            check(page.invoked("delete_snapshot") == "[]") { page.invoked("delete_snapshot") }

            // confirmed: with the password the dialog asks for
            page.choose("#snapshots-list", "Delete")
            page.locator("#confirm-dialog-submit").click()
            assertThat(page.locator("#password-dialog-title")).hasText("Delete")
            assertThat(page.locator("#password-dialog-hint")).hasText("My Backups")
            page.locator("#password-dialog-password").fill("secret")
            page.locator("#password-dialog-submit").click()
            assertThat(page.locator("#snapshots-status")).hasText("The snapshot aaaaaaaa is deleted.")
            assertThat(page.locator("#snapshots-list > li")).hasCount(1)
            val id = "a".repeat(64)
            check(
                page.invoked("delete_snapshot") ==
                    """[{"repositoryId":1,"snapshotId":"$id","password":null,"remember":false},""" +
                    """{"repositoryId":1,"snapshotId":"$id","password":"secret","remember":false}]""",
            ) { page.invoked("delete_snapshot") }
        }
    }
}
