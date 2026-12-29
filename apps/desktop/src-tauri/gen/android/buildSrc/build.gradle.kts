plugins {
    `kotlin-dsl`
}

gradlePlugin {
    plugins {
        create("pluginsForCoolKids") {
            id = "rust"
            implementationClass = "RustPlugin"
        }
    }
}

repositories {
    google()
    mavenCentral()
}

dependencies {
    compileOnly(gradleApi())
    implementation("com.android.tools.build:gradle:9.3.1")
    // The Android plugin brings an older Kotlin, and what is loaded here wins over the
    // version in ../build.gradle.kts. Keep the two the same.
    runtimeOnly("org.jetbrains.kotlin:kotlin-gradle-plugin:2.4.21")
}

