plugins {
    id("com.android.library")
}

android {
    namespace = "ch.smithery.amboss.shell"
    compileSdk = 35

    defaultConfig {
        minSdk = 24
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_11
        targetCompatibility = JavaVersion.VERSION_11
    }

    sourceSets["main"].java.setSrcDirs(listOf("src/main/java"))
    sourceSets["test"].java.setSrcDirs(listOf("src/test/java"))
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_11
    }
}

dependencies {
    implementation("org.jetbrains.kotlin:kotlin-stdlib")
    // The calls suspend and the views are StateFlows; the app's own
    // coroutines (kotlinx-coroutines-android) resolve to the same version.
    api("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.11.0")
    // The runtime the app's generated Kotlin typed layer writes its
    // messages with (it reads them itself), stated here once for every app:
    // `api`, so the app's Kotlin compiles against it through this library.
    // 25.2.10 is Maven Central's newest – flatc's 25.9.23 is not published
    // for Java –, and the layer takes any version from 1.12.0 on: unlike
    // flatc's Kotlin it calls no `Constants.FLATBUFFERS_<version>()`.
    api("com.google.flatbuffers:flatbuffers-java:25.2.10")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.11.0")
}
