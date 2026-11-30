plugins {
    id("sak.java-conventions")
    kotlin("jvm")
    kotlin("plugin.serialization")
    id("org.jlleitschuh.gradle.ktlint")
}

val libs = the<VersionCatalogsExtension>().named("libs")

dependencies {
    implementation(libs.findLibrary("kotlin-logging").get())

    testImplementation(libs.findLibrary("kotest-assertions-core").get())
    testRuntimeOnly(libs.findLibrary("logback-classic").get())
}

// no star imports (.editorconfig); the generated code below build/, e.g. the classes of jooq, is not checked
ktlint {
    version = libs.findVersion("ktlint").get().requiredVersion
    filter { exclude { it.file.path.contains("${File.separator}build${File.separator}") } }
}
