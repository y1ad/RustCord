package dev.rustcord.android;

import android.content.Intent;

import com.google.androidgamesdk.GameActivity;

/**
 * Hosts the Rust/egui UI (library rustcord_android, entry point android_main).
 * The Rust side calls {@link #startLogin()} through JNI.
 */
public class MainActivity extends GameActivity {
    static {
        System.loadLibrary("rustcord_android");
    }

    /** Opens Discord's own login page; LoginActivity leaves the token in files/token. */
    public void startLogin() {
        runOnUiThread(() -> startActivity(new Intent(this, LoginActivity.class)));
    }
}
