import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("org.jetbrains.kotlin.jvm")
    id("org.jetbrains.kotlin.plugin.serialization")
}

// Bytecode for Java 17, the app's target, whatever JDK runs the build.
java {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
}
kotlin { compilerOptions { jvmTarget.set(JvmTarget.JVM_17) } }

dependencies {
    api("org.jetbrains.kotlinx:kotlinx-serialization-json:1.8.1")
    // Reads and fetches the repos cloned on the phone; 5.13 is the last line built for Java 8, which Android runs.
    api("org.eclipse.jgit:org.eclipse.jgit:5.13.3.202401111512-r")
    testImplementation(kotlin("test"))
}

// The tree is laid out by the shared Rust core (core/ at the repo's root) through
// android/native; the tests load it built for this machine, from the repo's build/target.
val repoRoot = rootDir.parentFile
val cargoTarget = repoRoot.resolve("build/target")
val buildNative by tasks.registering(Exec::class) {
    workingDir = repoRoot
    environment("CARGO_TARGET_DIR", cargoTarget.absolutePath)
    commandLine("cargo", "build", "--locked", "-p", "gitstat-native", "--release")
}

tasks.test {
    useJUnitPlatform()
    dependsOn(buildNative)
    systemProperty("java.library.path", cargoTarget.resolve("release").absolutePath)
}
