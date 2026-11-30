// the bodies of the api, generated at build time from openapi.json at the root of the repository;
// never edited or copied by hand
plugins {
    alias(libs.plugins.kotlin.jvm)
    alias(libs.plugins.kotlin.serialization)
    alias(libs.plugins.openapi.generator)
}

// the schemas the apps read and send; the others (e.g. the pages, which a generic PageResponse of
// core reads) are not generated
val models =
    listOf(
        "InfoResponse",
        "LoginRequest",
        "ExchangeRequest",
        "PasswordLoginRequest",
        "ExchangeResponse",
        "ConnectExchangeRequest",
        "WhoAmIResponse",
        "PaginationResponse",
        "FileResponse",
        "ApiErrorMessage",
        "ApiErrorResponse",
        "GroceryListResponse",
        "GroceryListRequest",
        "GroceryItemResponse",
        "GroceryNewItemRequest",
        "GroceryItemRequest",
        "GroceryPhotoRequest",
        "GroceryCategoryResponse",
        "GroceryCategoryRequest",
        "GroceryCategoryOrderRequest",
        "GroceryItemCategoryRequest",
        "GrocerySuggestionResponse",
        "GrocerySettingsResponse",
        "GroceryDiscoveredResponse",
        "GroceryDiscoveredItemResponse",
        "LabelResponse",
        "PhotoResponse",
        "RecordingResponse",
        "NoteResponse",
        "NoteRequest",
        "DiscoverTextResponse",
        "NotesSettingsResponse",
        "UserSettingsResponse",
        "UserSettingScopeResponse",
        "UserSettingResponse",
        "TodoListResponse",
        "TodoListRequest",
        "TodoItemResponse",
        "TodoNewItemRequest",
        "TodoItemRequest",
        "TodoDoneRequest",
        "TodoPriorityRequest",
        "TodoDueDateRequest",
        "TodoPurgeRequest",
    )

val spec = rootProject.layout.projectDirectory.file("../openapi.json")
val generated = layout.buildDirectory.dir("generated/openapi")

openApiGenerate {
    generatorName.set("kotlin")
    inputSpec.set(spec.asFile.path)
    outputDir.set(generated.get().asFile.path)
    modelPackage.set("io.pelle.sak.api.model")
    globalProperties.set(
        mapOf(
            "models" to models.joinToString(","),
            "modelDocs" to "false",
            "modelTests" to "false",
        ),
    )
    configOptions.set(
        mapOf(
            "serializationLibrary" to "kotlinx_serialization",
            "sourceFolder" to "src/main/kotlin",
            "enumPropertyNaming" to "UPPERCASE",
        ),
    )
    // the document has no formats: an integer is an Int, an amount a Double, a time a String. Int is
    // enough for FileResponse.size: the backend takes files far below 2 GB (FileService.DEFAULT_MAX_SIZE)
    // a value of a setting is any primitive, a JsonPrimitive of the backend; the generator names its type
    // after the first setting with one
    typeMappings.set(
        mapOf(
            "number" to "kotlin.Double",
            "integer" to "kotlin.Int",
            "SettingResponseDefault" to "kotlinx.serialization.json.JsonPrimitive",
        ),
    )
    importMappings.set(mapOf("SettingResponseDefault" to "kotlinx.serialization.json.JsonPrimitive"))
    cleanupOutput.set(true)
}

// the fields of a model that are a secret or name the user: the generated toString leaves them out,
// e.g. of a log line or the message of a failed test (SEC-62). A field that is gone fails the build
val hidden =
    mapOf(
        "ExchangeRequest" to listOf("token", "nonce"),
        "ConnectExchangeRequest" to listOf("token", "verifier"),
        "ExchangeResponse" to listOf("sessionToken", "email"),
        "LoginRequest" to listOf("email", "nonce"),
        "PasswordLoginRequest" to listOf("password"),
        "WhoAmIResponse" to listOf("username", "name"),
    )

// the spec is a path to the plugin; its content is the input, so a new openapi.json generates the models again
val generate =
    tasks.named("openApiGenerate") {
        inputs.file(spec).withPathSensitivity(PathSensitivity.RELATIVE)
        inputs.property("hidden", hidden)
        outputs.dir(generated)
        val models = generated.map { it.dir("src/main/kotlin/io/pelle/sak/api/model") }
        doLast {
            hidden.forEach { (model, fields) ->
                val file = models.get().file("$model.kt").asFile
                val text = file.readText()
                val head =
                    Regex("data class $model \\((.*?)\\n\\) \\{", RegexOption.DOT_MATCHES_ALL).find(text)
                        ?: error("openApiGenerate: no data class $model")
                val names = Regex("val (\\w+):").findAll(head.groupValues[1]).map { it.groupValues[1] }.toList()
                check(names.containsAll(fields)) { "openApiGenerate: $model has no ${fields - names.toSet()}" }
                val shown = names.joinToString(", ") { if (it in fields) "$it=***" else "$it=\$$it" }
                val end = head.range.last + 1
                file.writeText(text.substring(0, end) + "\n    override fun toString() = \"$model($shown)\"\n" + text.substring(end))
            }
        }
    }

// java 17 on the jdk gradle runs on (no toolchain); the sources come from the task, so an import of
// the IDE generates them too
java {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
    sourceSets.main {
        kotlin.srcDir(generate.map { generated.get().dir("src/main/kotlin") })
    }
}

dependencies {
    implementation(libs.kotlinx.serialization.json)
}
