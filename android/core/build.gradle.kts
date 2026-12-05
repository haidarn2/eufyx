// Pure Kotlin/JVM: the eufy cloud + HomeBase P2P protocol, media framing and crypto. No Android APIs, so it
// runs and is tested on a desktop JVM against the real HomeBase, and the app links it unchanged.
plugins {
    alias(libs.plugins.kotlin.jvm)
    `java-library`
    application
}

// Bytecode for Java 17 (what the app targets), built by whichever JDK runs Gradle.
java {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
}
kotlin {
    compilerOptions { jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17) }
}

dependencies {
    api(project(":api"))
    implementation(libs.kotlinx.coroutines.core)
    implementation(libs.kotlinx.serialization.json)
    implementation(libs.okhttp)
    testImplementation(libs.junit)
}

// `gradlew :core:run --args="..."` runs the desktop probe (dev.eufyfix.core.tools.Probe).
application {
    mainClass.set("dev.eufyfix.core.tools.ProbeKt")
}

// The probe talks UDP to the HomeBase; on Windows the JDK running it needs an inbound firewall rule (replies come
// from the HomeBase's session port, not the one we sent to). `-PprobeJava=<path to java.exe>` picks such a JDK.
tasks.named<JavaExec>("run") {
    providers.gradleProperty("probeJava").orNull?.let { setExecutable(it) }
}
