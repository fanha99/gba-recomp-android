plugins {
    id("com.android.application")
}

android {
    namespace = "com.gbarecomp.port"
    compileSdk = 37

    defaultConfig {
        applicationId = "com.gbarecomp.port"
        // API 24 is what the Rust side is built against; it is also the
        // oldest release whose linker handles everything we do here.
        minSdk = 24
        targetSdk = 37
        versionCode = 1
        versionName = "0.1-m1"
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

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}
