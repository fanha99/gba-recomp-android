import java.util.Properties

plugins {
    id("com.android.application")
}

// Where the release signing key is, if there is one. The key itself never
// lives in this repository: either `android/keystore.properties` names one
// (see docs/release.md) or the four GBA_KEY* variables are set in the
// environment. With neither, a release build still runs and produces an
// unsigned APK - useful for a size check, but Android will not install it.
val keystore = Properties().apply {
    val f = rootProject.file("keystore.properties")
    if (f.isFile) f.inputStream().use { load(it) }
}

fun signingValue(key: String, variable: String): String? =
    keystore.getProperty(key) ?: System.getenv(variable)

val keystorePath: String? = signingValue("storeFile", "GBA_KEYSTORE")

android {
    namespace = "com.gbarecomp.port"
    compileSdk = 37

    defaultConfig {
        applicationId = "com.gbarecomp.port"
        // API 24 is what the Rust side is built against; it is also the
        // oldest release whose linker handles everything we do here.
        minSdk = 24
        targetSdk = 37
        versionCode = 2
        versionName = "0.2.0"
        ndk {
            // arm64 only: a 32-bit phone cannot hold a translation this size,
            // and every device worth targeting has been arm64 for a decade.
            abiFilters += "arm64-v8a"
        }
    }

    sourceSets {
        named("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
    }

    packaging {
        jniLibs {
            // Keep the libraries as real files in the app's lib directory:
            // the engine dlopens libtcc.so by name at run time.
            useLegacyPackaging = true
        }
    }

    signingConfigs {
        if (keystorePath != null) {
            create("release") {
                storeFile = rootProject.file(keystorePath)
                storePassword = signingValue("storePassword", "GBA_KEYSTORE_PASSWORD")
                keyAlias = signingValue("keyAlias", "GBA_KEY_ALIAS") ?: "release"
                keyPassword = signingValue("keyPassword", "GBA_KEY_PASSWORD")
                    ?: storePassword
            }
        }
    }

    buildTypes {
        release {
            // Nothing to shrink: no dependencies, and all of the work is in a
            // native library R8 cannot see into.
            isMinifyEnabled = false
            signingConfig = signingConfigs.findByName("release")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}
