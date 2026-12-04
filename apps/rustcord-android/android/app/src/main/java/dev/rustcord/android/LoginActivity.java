package dev.rustcord.android;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.Intent;
import android.graphics.Bitmap;
import android.net.Uri;
import android.os.Bundle;
import android.util.Log;
import android.webkit.CookieManager;
import android.webkit.JavascriptInterface;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebStorage;
import android.webkit.WebView;
import android.webkit.WebViewClient;

import androidx.webkit.WebViewCompat;
import androidx.webkit.WebViewFeature;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.math.BigInteger;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.util.Collections;

/**
 * Discord's own login page in a fresh WebView (password, 2FA, captcha, QR).
 * login-handoff.js picks up the session token Discord gives its own page and
 * hands it over; it is written to files/token (app-private) for the Rust side.
 */
public class LoginActivity extends Activity {
    private static final String TAG = "rustcord-login";
    private WebView web;
    private String nonce;
    private String script;
    private boolean docStartScript;
    private boolean delivered;

    private static boolean trusted(String url) {
        if (url == null) return false;
        Uri u = Uri.parse(url);
        return "https".equals(u.getScheme()) && "discord.com".equals(u.getHost());
    }

    private static boolean allowedInside(Uri u) {
        String h = u.getHost();
        if (!"https".equals(u.getScheme()) || h == null) return false;
        return h.equals("discord.com") || h.endsWith(".discord.com") || h.equals("hcaptcha.com") || h.endsWith(".hcaptcha.com");
    }

    private String loadScript() throws Exception {
        try (InputStream in = getAssets().open("login-handoff.js")) {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] buf = new byte[4096];
            int n;
            while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
            return out.toString("UTF-8").replace("__RUSTCORD_NONCE__", nonce);
        }
    }

    private void wipe() {
        CookieManager.getInstance().removeAllCookies(null);
        CookieManager.getInstance().flush();
        WebStorage.getInstance().deleteAllData();
    }

    @SuppressLint({"SetJavaScriptEnabled", "JavascriptInterface"})
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        nonce = new BigInteger(128, new SecureRandom()).toString(16);
        try {
            script = loadScript();
        } catch (Exception e) {
            Log.e(TAG, "login script: " + e);
            finish();
            return;
        }

        wipe(); // always a fresh, logged-out page
        web = new WebView(this);
        setContentView(web);

        WebSettings ws = web.getSettings();
        ws.setJavaScriptEnabled(true);
        ws.setDomStorageEnabled(true);
        ws.setSaveFormData(false);
        ws.setAllowFileAccess(false);
        ws.setAllowContentAccess(false);
        CookieManager.getInstance().setAcceptThirdPartyCookies(web, true); // the captcha frame

        web.addJavascriptInterface(new Bridge(), "RustCordLogin");

        if (WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
            WebViewCompat.addDocumentStartJavaScript(web, script, Collections.singleton("https://discord.com"));
            docStartScript = true;
        }

        web.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageStarted(WebView view, String url, Bitmap favicon) {
                if (!docStartScript && trusted(url)) view.evaluateJavascript(script, null);
            }

            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest req) {
                Uri u = req.getUrl();
                if (allowedInside(u)) return false;
                try {
                    startActivity(new Intent(Intent.ACTION_VIEW, u));
                } catch (Exception ignored) {
                }
                return true;
            }
        });
        web.loadUrl("https://discord.com/login");
    }

    @Override
    public void onBackPressed() {
        if (web != null && web.canGoBack()) web.goBack();
        else super.onBackPressed();
    }

    @Override
    protected void onDestroy() {
        if (web != null) {
            web.removeJavascriptInterface("RustCordLogin");
            web.destroy();
        }
        super.onDestroy();
    }

    private void finishWith(String token) {
        if (delivered) return;
        if (token == null || token.length() < 16 || token.length() > 2048 || token.matches(".*\\s.*")) return;
        if (!trusted(web.getUrl())) return;
        delivered = true;
        try {
            File tmp = new File(getFilesDir(), "token.tmp");
            try (FileOutputStream o = new FileOutputStream(tmp)) {
                o.write(token.getBytes(StandardCharsets.UTF_8));
            }
            if (!tmp.renameTo(new File(getFilesDir(), "token"))) throw new Exception("rename failed");
        } catch (Exception e) {
            Log.e(TAG, "saving the login: " + e);
            delivered = false;
            return;
        }
        wipe();
        finish();
    }

    private final class Bridge {
        @JavascriptInterface
        public void deliver(String n, String token) {
            if (nonce.equals(n)) runOnUiThread(() -> finishWith(token));
        }

        @JavascriptInterface
        public void diag(String n, String msg) {
            if (nonce.equals(n)) Log.i(TAG, msg); // status lines only, never credentials
        }
    }
}
