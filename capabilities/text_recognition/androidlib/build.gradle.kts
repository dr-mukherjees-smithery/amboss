plugins {
    id("com.android.library")
}

android {
    namespace = "ch.smithery.amboss.textrecognition"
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
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_11
    }
}

dependencies {
    // AmbossFailure: the typed failures.
    implementation(project(":amboss_ffi_android"))
    implementation("org.jetbrains.kotlin:kotlin-stdlib")
    // ML Kit Digital Ink: the recognizer and its models.
    // `api`: HandwritingModel, which the app calls, speaks its types.
    api("com.google.mlkit:digital-ink-recognition:19.0.0")
}
