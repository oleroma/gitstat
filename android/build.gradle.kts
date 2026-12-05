// Everything Gradle makes goes in the repo's build/ folder (AGENTS.md "Builds").
subprojects {
    layout.buildDirectory.set(rootDir.parentFile.resolve("build/android/$name"))
}

// detekt checks the Kotlin against detekt.yml's complexity limits, in the full checks
// (.agents/hooks/full-check). Its own Kotlin compiler stays apart from the build's.
val detektCli by configurations.creating
dependencies { detektCli("io.gitlab.arturbosch.detekt:detekt-cli:1.23.8") }
tasks.register<JavaExec>("detekt") {
    description = "Checks the Kotlin against detekt.yml."
    classpath = detektCli
    mainClass.set("io.gitlab.arturbosch.detekt.cli.Main")
    jvmArgs("--add-opens=java.base/java.lang=ALL-UNNAMED")
    val input = listOf("app/src", "core/src").map { file(it) }.filter { it.exists() }
    inputs.files(input, file("detekt.yml"))
    args("--config", file("detekt.yml").path, "--input", input.joinToString(",") { it.path })
}
