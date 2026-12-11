plugins {
    id("com.android.library")
}

android {
    namespace = "ch.smithery.amboss.store"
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
    // Google Play Billing; 9.x is accepted for new apps and updates until
    // 2028-08-31 (developer.android.com/google/play/billing/deprecation-faq).
    implementation("com.android.billingclient:billing:9.1.0")
    // Play Billing 9 maps a blocked Play Store to BILLING_UNAVAILABLE with
    // AndroidX core 1.9 or later.
    implementation("androidx.core:core-ktx:1.13.1")
    testImplementation("junit:junit:4.13.2")
}
