import java.io.File
import java.util.Properties
import java.util.zip.ZipFile
import java.util.zip.ZipInputStream
import org.gradle.api.GradleException
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

val tauriProperties = Properties().apply {
    val propFile = file("tauri.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

fun signingValue(name: String): String? =
    (findProperty(name) as? String)?.takeIf { it.isNotBlank() }
        ?: System.getenv(name)?.takeIf { it.isNotBlank() }

val fractureAndroidKeystorePath = signingValue("FRACTURE_ANDROID_KEYSTORE_PATH")
val fractureAndroidKeystorePassword = signingValue("FRACTURE_ANDROID_KEYSTORE_PASSWORD")
val fractureAndroidKeyAlias = signingValue("FRACTURE_ANDROID_KEY_ALIAS")
val fractureAndroidKeyPassword =
    signingValue("FRACTURE_ANDROID_KEY_PASSWORD") ?: fractureAndroidKeystorePassword
val fractureAndroidRequireReleaseSigning =
    signingValue("FRACTURE_ANDROID_REQUIRE_RELEASE_SIGNING") == "true"
val fractureAndroidReleaseSigningConfigured =
    fractureAndroidKeystorePath != null &&
        fractureAndroidKeystorePassword != null &&
        fractureAndroidKeyAlias != null &&
        fractureAndroidKeyPassword != null

if (fractureAndroidRequireReleaseSigning && !fractureAndroidReleaseSigningConfigured) {
    throw GradleException(
        "Android release signing is required. Configure FRACTURE_ANDROID_KEYSTORE_PATH, " +
            "FRACTURE_ANDROID_KEYSTORE_PASSWORD, FRACTURE_ANDROID_KEY_ALIAS, and " +
            "FRACTURE_ANDROID_KEY_PASSWORD."
    )
}

android {
    compileSdk = 36
    namespace = "io.fracture.client"
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = "io.fracture.client"
        minSdk = 28
        targetSdk = 36
        versionCode = tauriProperties.getProperty("tauri.android.versionCode", "1").toInt()
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
    }
    signingConfigs {
        if (fractureAndroidReleaseSigningConfigured) {
            create("fractureRelease") {
                storeFile = file(fractureAndroidKeystorePath!!)
                storePassword = fractureAndroidKeystorePassword
                keyAlias = fractureAndroidKeyAlias
                keyPassword = fractureAndroidKeyPassword
            }
        }
    }
    buildTypes {
        getByName("debug") {
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            packaging {
                jniLibs.keepDebugSymbols.add("*/arm64-v8a/*.so")
                jniLibs.keepDebugSymbols.add("*/armeabi-v7a/*.so")
                jniLibs.keepDebugSymbols.add("*/x86/*.so")
                jniLibs.keepDebugSymbols.add("*/x86_64/*.so")
            }
        }
        getByName("release") {
            isMinifyEnabled = true
            proguardFiles(
                *fileTree(".") { include("**/*.pro") }
                    .plus(getDefaultProguardFile("proguard-android-optimize.txt"))
                    .toList().toTypedArray()
            )
            if (fractureAndroidReleaseSigningConfigured) {
                signingConfig = signingConfigs.getByName("fractureRelease")
            }
        }
    }
    buildFeatures {
        buildConfig = true
    }

    fun aarContainsMobileApi(aarFile: File): Boolean {
        if (!aarFile.exists()) return false
        return ZipFile(aarFile).use { aarZip ->
            val classesEntry = aarZip.getEntry("classes.jar") ?: return@use false
            ZipInputStream(aarZip.getInputStream(classesEntry)).use { jarStream ->
                var found = false
                var entry = jarStream.nextEntry
                while (entry != null) {
                    if (entry.name == "mobile/Mobile.class") {
                        found = true
                        break
                    }
                    entry = jarStream.nextEntry
                }
                found
            }
        }
    }

    val explicitRelayLane = (findProperty("fractureRelayLane") as? String)?.trim()?.lowercase()
    val useCombinedRelayLane = when (explicitRelayLane) {
        "combined" -> true
        "stock" -> false
        else -> aarContainsMobileApi(file("libs/libXray.aar"))
    }
    defaultConfig.buildConfigField(
        "boolean",
        "FRACTURE_RELAY_COMBINED_LANE",
        useCombinedRelayLane.toString(),
    )
    sourceSets.getByName("main").java.srcDir(
        if (useCombinedRelayLane) "src/relayCombined/java" else "src/relayStock/java"
    )
}

rust {
    rootDirRel = "../../../"
}

dependencies {
    implementation(fileTree(mapOf("dir" to "libs", "include" to listOf("*.aar"))))
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.8.0")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.14.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20260814")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.7.0")
}

apply(from = "tauri.build.gradle.kts")
kotlin {
    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_1_8)
    }
}
