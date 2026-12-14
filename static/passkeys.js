// The forms still support password registration and sign-in without WebAuthn.
(function () {
  "use strict";
  if (!window.isSecureContext || !window.PublicKeyCredential || !navigator.credentials ||
      location.hostname === "127.0.0.1") return;

  function decode(value) {
    return Uint8Array.from(atob(value.replace(/-/g, "+").replace(/_/g, "/")), c => c.charCodeAt(0));
  }

  function encode(buffer) {
    let binary = "";
    for (const byte of new Uint8Array(buffer)) binary += String.fromCharCode(byte);
    return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  }

  function serialize(key) {
    if (key.toJSON) return key.toJSON();
    const response = {};
    for (const field of ["clientDataJSON", "attestationObject", "authenticatorData", "signature", "userHandle"]) {
      if (key.response[field]) response[field] = encode(key.response[field]);
    }
    if (key.response.getTransports) response.transports = key.response.getTransports();
    return { id: key.id, rawId: encode(key.rawId), type: key.type, response,
      clientExtensionResults: key.getClientExtensionResults() };
  }

  async function options(url, body, signal) {
    const response = await fetch(url, { method: "POST", body, signal, redirect: "error" });
    const data = await response.json();
    if (!response.ok) throw new Error(data.error || "Please reload the page and try again.");
    const pk = data.publicKey;
    pk.challenge = decode(pk.challenge);
    if (pk.user) pk.user.id = decode(pk.user.id);
    for (const item of pk.excludeCredentials || pk.allowCredentials || []) item.id = decode(item.id);
    return data;
  }

  async function authenticate(csrf, signal) {
    const body = new URLSearchParams();
    if (csrf) body.set("csrf", csrf);
    const { publicKey, flow } = await options("/passkeys/request", body, signal);
    const credential = await navigator.credentials.get({publicKey, signal, mediation: signal ? "conditional" : "optional"});
    return JSON.stringify({flow, credential: serialize(credential)});
  }

  // Post through the regular navigation flow so redirects and the single-use
  // recovery code page have exactly the same behavior as with a password.
  function finish(form, values) {
    const post = document.createElement("form");
    post.method = "post";
    post.action = form.action;
    for (const [name, value] of values) {
      const field = document.createElement("input");
      field.type = "hidden";
      field.name = name;
      field.value = value;
      post.append(field);
    }
    document.body.append(post);
    post.submit();
  }

  async function attempt(form, button, run) {
    const status = form.querySelector("[data-key-status]");
    status.hidden = true;
    button.disabled = true;
    try {
      await run();
    } catch (e) {
      if (e.name === "NotAllowedError" || e.name === "AbortError") {
        status.textContent = "The passkey request was cancelled or timed out. Please try again.";
      } else if (e.name === "InvalidStateError") {
        status.textContent = "You already have a passkey here. Choose a different device or password manager.";
      } else {
        status.textContent = e.name === "Error" ? e.message : "Couldn’t use a passkey. Please try again.";
      }
      status.hidden = false;
    } finally {
      button.disabled = false;
    }
  }

  const login = document.querySelector("[data-key-login]");
  if (login) {
    login.hidden = false;
    const button = login.querySelector("button");
    let autofill;
    async function signIn(signal) {
      const passkey = await authenticate(null, signal);
      const fields = new FormData(login);
      fields.set("passkey", passkey);
      finish(login, fields);
    }
    button.addEventListener("click", () => {
      if (autofill) autofill.abort();
      attempt(login, button, () => signIn());
    });
    if (PublicKeyCredential.isConditionalMediationAvailable) {
      autofill = new AbortController();
      PublicKeyCredential.isConditionalMediationAvailable().then(available => {
        if (available && !autofill.signal.aborted) return signIn(autofill.signal);
      }).catch(() => { /* The explicit button still works without autofill. */ });
    }
  }

  // Validate all non-password fields before asking the user to create a key.
  function fieldsWithoutPassword(form) {
    const password = form.elements.password;
    if (password) password.disabled = true;
    try {
      return form.reportValidity() ? new URLSearchParams(new FormData(form)) : null;
    } finally {
      if (password) password.disabled = false;
    }
  }

  async function enroll(form, body, url) {
    const { publicKey, flow } = await options(url, body);
    const credential = await navigator.credentials.create({publicKey});
    for (const name of ["via", "assertion", "password"]) body.delete(name);
    body.set("passkey", JSON.stringify({flow, credential: serialize(credential)}));
    finish(form, body);
  }

  const signup = document.querySelector("[data-key-signup]");
  if (signup) {
    const form = signup.closest("form");
    const button = signup.querySelector("button");
    signup.hidden = false;
    button.addEventListener("click", () => {
      const fields = fieldsWithoutPassword(form);
      if (!fields) return;
      fields.set("via", signup.dataset.keySignup);
      attempt(form, button, () => enroll(form, fields, "/passkeys/register"));
    });
  }

  document.querySelectorAll("[data-no-passkeys]").forEach(el => { el.hidden = true; });
  const add = document.querySelector("[data-add-passkey]");
  if (add) {
    add.hidden = false;
    add.addEventListener("submit", event => {
      event.preventDefault();
      const fields = new URLSearchParams(new FormData(add));
      attempt(add, event.submitter || add.querySelector("button"), () => enroll(add, fields, "/account/passkeys/add"));
    });
  }
  document.querySelectorAll("[data-verify-key]").forEach(button => {
    const form = button.form;
    button.hidden = false;
    button.addEventListener("click", () => {
      const fields = fieldsWithoutPassword(form);
      if (!fields) return;
      attempt(form, button, async () => {
        fields.set("assertion", await authenticate(fields.get("csrf")));
        if (form === add) return enroll(form, fields, "/account/passkeys/add");
        finish(form, fields);
      });
    });
  });
})();
