// the bodies of the api, generated at build time from openapi.json at the root of the repository;
// never edited or copied by hand
plugins {
    alias(libs.plugins.kotlin.jvm)
    alias(libs.plugins.kotlin.serialization)
    alias(libs.plugins.openapi.generator)
}

val spec = rootProject.layout.projectDirectory.file("../openapi.json")

// the tags of the operations the apps call; every schema these operations read or send, and every
// schema those refer to, is generated. The pages are inline in each list, a generic PageResponse of
// core reads them
val tags = setOf("info", "auth", "user settings", "files", "labels", "grocery", "notes", "todo")

// schemas of these tags no app reads or sends: the value of a setting is a JsonObject the api builds,
// the connect of an app by its QR code is the web app's (its link carries the connect token)
val excluded = setOf("JsonElement", "ConnectRequest", "ConnectResponse", "ConnectStatusResponse")

// the names of the schemas every $ref below the json refers to
fun refs(json: Any?): Set<String> =
    when (json) {
        is Map<*, *> -> json.flatMap { (key, value) -> if (key == "\$ref") setOf((value as String).substringAfterLast('/')) else refs(value) }.toSet()
        is List<*> -> json.flatMap(::refs).toSet()
        else -> emptySet()
    }

@Suppress("UNCHECKED_CAST")
val models: List<String> =
    run {
        val document = groovy.json.JsonSlurper().parse(spec.asFile) as Map<String, Any?>
        val schemas = (document["components"] as Map<String, Any?>)["schemas"] as Map<String, Any?>
        val operations =
            (document["paths"] as Map<String, Map<String, Any?>>)
                .values
                .flatMap { it.values }
                .filterIsInstance<Map<String, Any?>>()
                .filter { operation -> (operation["tags"] as? List<*>).orEmpty().any { it in tags } }
        val found = refs(operations).minus(excluded).toMutableSet()
        var added: Set<String> = found.toSet()
        while (added.isNotEmpty()) {
            added = added.flatMap { refs(schemas[it]) }.toSet() - excluded - found
            found += added
        }
        check(found.all { it in schemas }) { "openApiGenerate: no schema ${found - schemas.keys}" }
        found.sorted()
    }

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

// the words of a field name (camelCase) that tell it is a secret or names the user: a generated field
// with one of them fails the build until it is in hidden, so no new schema shows one by accident
val secretWords = setOf("token", "password", "secret", "key", "email", "nonce", "verifier", "challenge", "username", "link")

// the spec is a path to the plugin; its content is the input, so a new openapi.json generates the models again
val generate =
    tasks.named("openApiGenerate") {
        inputs.file(spec).withPathSensitivity(PathSensitivity.RELATIVE)
        inputs.property("hidden", hidden)
        outputs.dir(generated)
        val models = generated.map { it.dir("src/main/kotlin/io/pelle/sak/api/model") }
        doLast {
            val unhidden =
                models.get().asFile.listFiles().orEmpty().filter { it.extension == "kt" }.flatMap { file ->
                    Regex("data class (\\w+) \\((.*?)\\n\\)", RegexOption.DOT_MATCHES_ALL).findAll(file.readText()).flatMap { head ->
                        val model = head.groupValues[1]
                        Regex("val (\\w+):")
                            .findAll(head.groupValues[2])
                            .map { it.groupValues[1] }
                            .filter { field -> field.split(Regex("(?=[A-Z])")).any { it.lowercase() in secretWords } }
                            .filterNot { field -> hidden[model].orEmpty().contains(field) }
                            .map { "$model.$it" }
                    }
                }
            check(unhidden.isEmpty()) { "openApiGenerate: $unhidden may be a secret, add it to hidden" }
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
