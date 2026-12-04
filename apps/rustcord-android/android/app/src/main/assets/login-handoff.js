// Adapted from RustCord's desktop login-handoff.js (itself from Serein, MIT OR Apache-2.0).
// Runs only in the freshly created login WebView, only on https://discord.com.
// Discord does the whole login (2FA, captcha, QR) itself; this only picks up the
// session token Discord gives its own page and hands it to the app.
(() => {
  if (window !== window.top || location.origin !== "https://discord.com") return;
  const nonce = "__RUSTCORD_NONCE__";
  const bridge = window.RustCordLogin;
  if (!bridge) return;
  let delivered = false;

  const apiPath = value => {
    try {
      const url = new URL(value, location.href);
      return url.origin === "https://discord.com" && /^\/api\/v\d+\//.test(url.pathname) ? url.pathname : null;
    } catch { return null; }
  };
  const allowed = value => apiPath(value) !== null;
  const isAuth = value => /^\/api\/v\d+\/(auth\/|users\/@me\/remote-auth\/login)/.test(apiPath(value) || "");
  const isTracking = value => {
    try {
      const url = new URL(value, location.href);
      return url.origin === "https://discord.com" && /^\/(api\/v\d+\/(science|metrics)|error-reporting-proxy)(\/|$)/.test(url.pathname);
    } catch { return false; }
  };
  const failLocally = xhr => setTimeout(() => {
    try {
      Object.defineProperty(xhr, "readyState", { value: 4, configurable: true });
      Object.defineProperty(xhr, "status", { value: 0, configurable: true });
      for (const type of ["readystatechange", "error", "loadend"]) xhr.dispatchEvent(new ProgressEvent(type));
    } catch {}
  }, 0);

  const diag = message => { try { bridge.diag(nonce, String(message).slice(0, 300)); } catch {} };
  const deliver = value => {
    if (delivered || typeof value !== "string" || value.length < 16 || value.length > 2048 || /\s/.test(value)) return;
    delivered = true;
    diag("signed in");
    try { bridge.deliver(nonce, value); } catch {}
  };
  const inspectAuth = (status, text) => {
    let data = null;
    try { data = JSON.parse(text); } catch { return; }
    if (!data || typeof data !== "object") return;
    if (typeof data.token === "string") return deliver(data.token);
    if (data.mfa === true) return diag("Discord asked for a 2FA code");
    if (data.captcha_key) return diag("Discord asked for a captcha");
    if (status >= 400) diag("Discord answered " + status);
  };

  const urls = new WeakMap();
  const open = XMLHttpRequest.prototype.open;
  const send = XMLHttpRequest.prototype.send;
  const setHeader = XMLHttpRequest.prototype.setRequestHeader;
  XMLHttpRequest.prototype.open = function(method, url, ...rest) {
    urls.set(this, String(url));
    return open.call(this, method, url, ...rest);
  };
  XMLHttpRequest.prototype.setRequestHeader = function(name, value) {
    if (allowed(urls.get(this)) && String(name).toLowerCase() === "authorization") deliver(value);
    return setHeader.call(this, name, value);
  };
  XMLHttpRequest.prototype.send = function(...args) {
    if (isTracking(urls.get(this))) { failLocally(this); return; }
    if (isAuth(urls.get(this))) {
      this.addEventListener("load", () => {
        try { inspectAuth(this.status, typeof this.response === "string" ? this.response : this.responseText); } catch {}
      });
    }
    return send.apply(this, args);
  };

  const originalFetch = window.fetch;
  window.fetch = function(input, init) {
    const url = input instanceof Request ? input.url : input;
    if (isTracking(url)) return Promise.reject(new TypeError("Failed to fetch"));
    if (allowed(url)) {
      const headers = new Headers((init && init.headers) || (input instanceof Request ? input.headers : undefined));
      deliver(headers.get("authorization"));
    }
    const result = originalFetch.apply(this, arguments);
    if (isAuth(url)) {
      result.then(resp => resp.clone().text().then(text => inspectAuth(resp.status, text))).catch(() => {});
    }
    return result;
  };

  if (navigator.sendBeacon) {
    const beacon = navigator.sendBeacon.bind(navigator);
    navigator.sendBeacon = (url, data) => isTracking(url) ? false : beacon(url, data);
  }

  // Passkey autofill answers instantly in embedded engines and gets Discord's page stuck.
  if (window.PublicKeyCredential) {
    try { PublicKeyCredential.isConditionalMediationAvailable = () => Promise.resolve(false); } catch {}
  }
  if (navigator.credentials && navigator.credentials.get) {
    const get = navigator.credentials.get.bind(navigator.credentials);
    navigator.credentials.get = function(options) {
      if (options && options.publicKey && options.mediation === "conditional") {
        return Promise.reject(new DOMException("Passkey autofill isn't available.", "NotAllowedError"));
      }
      return get(options);
    };
  }
})();
