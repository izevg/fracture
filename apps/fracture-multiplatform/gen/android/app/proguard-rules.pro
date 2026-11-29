# Add project specific ProGuard rules here.
# You can control the set of applied configuration files using the
# proguardFiles setting in build.gradle.
#
# For more details, see
#   http://developer.android.com/guide/developing/tools/proguard.html

# If your project uses WebView with JS, uncomment the following
# and specify the fully qualified class name to the JavaScript interface
# class:
#-keepclassmembers class fqcn.of.javascript.interface.for.webview {
#   public *;
#}

# Uncomment this to preserve the line number information for
# debugging stack traces.
#-keepattributes SourceFile,LineNumberTable

# If you keep the line number information, uncomment this to
# hide the original source file name.
#-renamesourcefileattribute SourceFile

# Preserve gomobile libXray classes/methods used via reflection in XrayRuntime.
-keep class libXray.LibXray { *; }
-keep class libXray.** { *; }
-keepclassmembers class libXray.LibXray {
    public static *;
}

# Preserve gomobile combined relay package (adapters/relay/mobile) across R8 shrinking.
-keep class mobile.** { *; }
-keep interface mobile.** { *; }
-keep class go.** { *; }

# Keep runtime bridge symbols referenced from reflective startup path.
-keep class io.fracture.client.xray.XrayRuntime { *; }

# Tauri instantiates plugins reflectively by FQN
# (register_android_plugin("io.fracture.client.plugin", ...)) and dispatches
# @Command methods by name; keep the plugin package intact.
-keep class io.fracture.client.plugin.** { *; }
-keepclassmembers class io.fracture.client.plugin.** {
    @app.tauri.annotation.Command <methods>;
}

# Stable FQNs referenced from AndroidManifest.xml.
-keep class io.fracture.client.MainActivity { *; }
-keep class io.fracture.client.FractureVpnService { *; }
-keep class io.fracture.client.update.AndroidUpdateReceiver { *; }
