plugins {
    id("com.android.library")
}

android {
    namespace = "ch.smithery.amboss.medialibrary"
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
    // AmbossJni: the application context and the activity on screen (the
    // permission prompt); AmbossFailure: the typed failures.
    implementation(project(":amboss_ffi_android"))
    implementation("org.jetbrains.kotlin:kotlin-stdlib")
    implementation("androidx.core:core-ktx:1.13.1")
    // HEIC → JPEG keeps the photo's EXIF (date, GPS).
    implementation("androidx.exifinterface:exifinterface:1.3.7")
    // HEVC → H.264 for receivers without an HEVC decoder.
    implementation("androidx.media3:media3-transformer:1.4.1")
    implementation("androidx.media3:media3-common:1.4.1")
    testImplementation("junit:junit:4.13.2")
}
