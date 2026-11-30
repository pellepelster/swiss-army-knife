package io.pelle.sak.backend

import com.lemonappdev.konsist.api.Konsist
import com.lemonappdev.konsist.api.verify.assertFalse
import com.lemonappdev.konsist.api.verify.assertTrue
import org.junit.jupiter.api.Test

// the routes, services and repositories of the backend (LAYER-1), read from the sources. A
// repository is a class or interface of sak-model named <name>Repository, a data class like
// ResticRepository (a repository of restic) is none. A name is found as a word in the text of a
// declaration, an import or a name written out in full alike; a star import is not allowed (.editorconfig)
class LayerTest {
    private val backend = Konsist.scopeFromProduction(moduleName = "sak-backend")

    private val repositories =
        Konsist
            .scopeFromProduction(moduleName = "sak-model")
            .let { model -> model.classes().filter { !it.hasDataModifier }.map { it.name } + model.interfaces().map { it.name } }
            .filter { it.endsWith("Repository") }
            .toSet()

    // the service of a repository is <name>Service unless it is here
    private val services =
        mapOf(
            // the sign outs are of the users
            "SignOutRepository" to "UserService",
            // the lists of every list-based app (LIST-1)
            "ListRepository" to "Lists",
        )

    private fun serviceOf(repository: String) = services[repository] ?: (repository.removeSuffix("Repository") + "Service")

    private fun String.mentions(name: String) = Regex("\\b$name\\b").containsMatchIn(this)

    @Test
    fun `the repositories of sak-model are found`() {
        assert("NoteRepository" in repositories && "ListRepository" in repositories) { repositories }
        assert("ResticRepository" !in repositories) { repositories }
    }

    @Test
    fun `a route never uses a repository (LAYER-1)`() {
        backend
            .functions()
            .filter { it.receiverType?.name == "Route" }
            .assertFalse { route -> repositories.any { route.text.mentions(it) } }
    }

    @Test
    fun `a repository is used only by its service (LAYER-1)`() {
        val declarations = backend.classes() + backend.objects() + backend.functions().filter { it.isTopLevel } + backend.properties().filter { it.isTopLevel }
        declarations.assertTrue { declaration ->
            repositories
                .filter { declaration.text.mentions(it) }
                .all { declaration.name == serviceOf(it) }
        }
    }
}
