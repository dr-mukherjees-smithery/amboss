plugins {
    id("com.android.library")
}

android {
    namespace = "ch.smithery.amboss.securehardware"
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
    // AmbossJni: the application context and the activity on screen.
    implementation(project(":amboss_ffi_android"))
    implementation("org.jetbrains.kotlin:kotlin-stdlib")
    testImplementation("junit:junit:4.13.2")
}
