plugins {
    id("com.android.library")
}

android {
    namespace = "ch.smithery.amboss.documentfolder"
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
    // AmbossJni: the application context; AmbossFailure: the typed failures.
    implementation(project(":amboss_ffi_android"))
    implementation("org.jetbrains.kotlin:kotlin-stdlib")
    // A folder the user picked (Storage Access Framework).
    implementation("androidx.documentfile:documentfile:1.1.0")
}
