plugins {
    id("com.android.application")
}

android {
    namespace = "dev.rustcord.android"
    compileSdk = 34

    defaultConfig {
        applicationId = "dev.rustcord.android"
        minSdk = 26
        targetSdk = 34
        versionCode = 1
        versionName = "0.1.0"
        // The Rust library is built by cargo-ndk into src/main/jniLibs.
        ndk { abiFilters += listOf("arm64-v8a") }
    }

    buildFeatures { prefab = true }

    signingConfigs {
        create("release") {
            val path = System.getenv("KEYSTORE_PATH")
            if (path != null) {
                storeFile = file(path)
                storePassword = System.getenv("KEYSTORE_PASS")
                keyAlias = System.getenv("KEY_ALIAS")
                keyPassword = System.getenv("KEYSTORE_PASS")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("release")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    lint { checkReleaseBuilds = false }
}

dependencies {
    // The Java half of GameActivity; the Rust android-activity crate ships the native half.
    // 2.0.2 is the version android-activity 0.6 (eframe 0.29) is built against.
    implementation("androidx.games:games-activity:2.0.2")
    implementation("androidx.appcompat:appcompat:1.6.1")
    implementation("androidx.core:core:1.13.1")
    implementation("androidx.webkit:webkit:1.11.0")
}
