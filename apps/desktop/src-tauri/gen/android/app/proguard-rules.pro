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
# ML Kit (QR scanner) finds its components by class name from the manifest and
# creates them through their no-argument constructor. R8's full mode keeps the
# classes but drops those constructors, so ML Kit starts without its barcode
# components and BarcodeScanning.getClient() throws on the UI thread: the app
# crashed on "Scan QR code" in release builds only.
-keep class * implements com.google.firebase.components.ComponentRegistrar {
    public <init>();
}

# LiteRT-LM's native library looks up its Kotlin classes by name and brings no rules
# of its own. kotlin-reflect is only used for tools declared by annotation; ours are not.
-keep class com.google.ai.edge.litertlm.** { *; }
-dontwarn kotlin.reflect.**
