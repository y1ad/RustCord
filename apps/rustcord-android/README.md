# RustCord for Android

Native Android build of RustCord: the Rust protocol crate (`crates/discord`) plus an egui UI laid out like Discord's Android app (server rail + channel list in a drawer, full-screen chat).

- `src/lib.rs`: the app (entry point `android_main`).
- `android/`: the Gradle shell: `MainActivity` (GameActivity) hosts the Rust library, `LoginActivity` shows Discord's own login page in a WebView and leaves the token in the app's private `files/token`.
- `.github/workflows/android.yml` builds the APK (cargo-ndk + Gradle). Run it from the Actions tab and download the `RustCord-android` artifact.

Optional repo secrets for a stable signature (so updates install over the old APK): `ANDROID_KEYSTORE_B64` (base64 of a .jks), `ANDROID_KEYSTORE_PASS`, `ANDROID_KEY_ALIAS`.

RustCord is unofficial and not endorsed by Discord; third-party clients are against Discord's Terms of Service.
