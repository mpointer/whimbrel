// Progressive enhancement only: every page, download link and form works without this.
(function () {
  "use strict";

  var params = new URLSearchParams(location.search);

  var header = document.querySelector(".site-header");
  var toggle = document.querySelector(".nav-toggle");
  if (header && toggle) {
    toggle.addEventListener("click", function () {
      var open = !header.hasAttribute("data-open");
      header.toggleAttribute("data-open", open);
      toggle.setAttribute("aria-expanded", String(open));
    });
  }

  function store(get, key, value) {
    try {
      if (get) return localStorage.getItem(key);
      localStorage.setItem(key, value);
    } catch (e) {}
    return null;
  }

  // First-touch attribution: remember where this visitor originally came from, so a
  // registration on a later page view is still credited to the campaign that brought them.
  var ATTR_KEY = "whimbrel_attribution";
  var attribution = null;
  try { attribution = JSON.parse(store(true, ATTR_KEY) || "null"); } catch (e) {}
  if (!attribution) {
    var ref = document.referrer && new URL(document.referrer).host !== location.host ? document.referrer : "";
    attribution = {
      utm_source: params.get("utm_source") || "",
      utm_medium: params.get("utm_medium") || "",
      utm_campaign: params.get("utm_campaign") || "",
      referrer: ref,
      landing_page: location.pathname + location.search,
    };
    store(false, ATTR_KEY, JSON.stringify(attribution));
  }

  function detectPlatform() {
    var p = params.get("platform");
    if (p === "mac" || p === "windows") return p;
    var ua = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.userAgent || "";
    if (/win/i.test(ua)) return "windows";
    if (/mac/i.test(ua)) return "mac";
    return null;
  }
  var platform = detectPlatform();

  // Windows on Arm: a download link arrives with ?arch=arm64. Remember it for this tab, so
  // the download-starting page starts the Arm installer.
  var ARCH_KEY = "whimbrel-arch";
  if (params.get("arch") === "arm64") {
    try { sessionStorage.setItem(ARCH_KEY, "arm64"); } catch (e) {}
  }
  function wantsArm() {
    try { return sessionStorage.getItem(ARCH_KEY) === "arm64"; } catch (e) { return false; }
  }

  // Put the visitor's own platform first wherever both are offered.
  if (platform === "windows") {
    document.querySelectorAll(".cta-actions, .hero-actions, .download-buttons").forEach(function (group) {
      var win = group.querySelector('[data-platform-link="windows"]');
      var mac = group.querySelector('[data-platform-link="mac"]');
      if (win && mac) {
        win.classList.replace("btn-ghost", "btn-primary");
        mac.classList.replace("btn-primary", "btn-ghost");
        group.insertBefore(win, mac);
      }
    });
  }

  // Current version labels, and the Windows on Arm choices once a release carries one.
  var versionEls = document.querySelectorAll("[data-version]");
  if (versionEls.length || document.querySelector("[data-arm-download]")) {
    fetch("/api/releases").then(function (r) { return r.ok ? r.json() : null; }).then(function (data) {
      if (!data) return;
      versionEls.forEach(function (el) {
        var rel = data[el.getAttribute("data-version")];
        if (rel && rel.version) el.textContent = "Version " + rel.version;
      });
      // The Windows on Arm link stays hidden until a release carries an arm64 installer.
      if (data.windows_arm && data.windows_arm.version) {
        document.querySelectorAll("[data-arm-download]").forEach(function (el) { el.hidden = false; });
      }
    }).catch(function () {});
  }

  // Downloads are counted with the campaign that brought the visitor (#1426): add the
  // first-touch tags to every download link. Without script the link still downloads.
  function tagged(href) {
    var q = new URLSearchParams();
    Object.keys(attribution).forEach(function (k) { if (attribution[k]) q.set(k, String(attribution[k]).slice(0, 500)); });
    var s = q.toString();
    return s ? href + (href.indexOf("?") < 0 ? "?" : "&") + s : href;
  }
  document.querySelectorAll('a[href^="/api/download/"]').forEach(function (a) {
    a.setAttribute("href", tagged(a.getAttribute("href")));
  });

  // Download-starting page: start the download for the chosen platform automatically.
  var autoDownload = document.querySelector("[data-auto-download]");
  if (autoDownload && platform) {
    var arm = platform === "windows" && wantsArm();
    document.querySelectorAll("[data-platform-name]").forEach(function (el) {
      el.textContent = platform === "mac" ? "Mac" : arm ? "Windows on Arm" : "Windows";
    });
    document.querySelectorAll("[data-install-help]").forEach(function (el) {
      el.hidden = el.getAttribute("data-install-help") !== platform;
    });
    var target = arm ? "windows-arm" : platform;
    setTimeout(function () { location.href = tagged("/api/download/" + target); }, 900);
  }

  // The form's messages on the translated sites (site/pages/es, site/pages/fr, site/pages/de).
  var lang = document.documentElement.lang;
  var localePrefix = lang === "es" ? "/es" : lang === "fr-CA" ? "/fr" : lang === "de" ? "/de" : "";
  var messages = {
    es: {
      "Enter your name.": "Escribe tu nombre.",
      "Enter a valid email address.": "Escribe un correo electrónico válido.",
      "Choose Mac or Windows.": "Elige Mac o Windows.",
      "Choose iPhone, Android or both.": "Elige iPhone, Android o ambos.",
      "Choose Mac, Windows or none.": "Elige Mac, Windows o ninguna.",
      "Registering…": "Registrando…",
      "Something went wrong. Please try again.": "Algo salió mal. Inténtalo de nuevo.",
      "Network error. Check your connection and try again.": "Error de red. Revisa tu conexión e inténtalo de nuevo.",
      "Check your email to confirm.": "Revisa tu correo para confirmar.",
      "You're already on the list.": "Ya estás en la lista.",
      "Choose the phone beta, Whimbrel for teams, or both.": "Elige la beta para el teléfono, Whimbrel para equipos o ambos.",
      "Sending…": "Enviando…",
      "We couldn't send the confirmation email. Please try again later.": "No pudimos enviar el correo de confirmación. Inténtalo más tarde.",
    },
    "fr-CA": {
      "Enter your name.": "Entrez votre nom.",
      "Enter a valid email address.": "Entrez une adresse courriel valide.",
      "Choose Mac or Windows.": "Choisissez Mac ou Windows.",
      "Choose iPhone, Android or both.": "Choisissez iPhone, Android ou les deux.",
      "Choose Mac, Windows or none.": "Choisissez Mac, Windows ou aucun.",
      "Registering…": "Inscription…",
      "Something went wrong. Please try again.": "Une erreur s’est produite. Veuillez réessayer.",
      "Network error. Check your connection and try again.": "Erreur réseau. Vérifiez votre connexion et réessayez.",
      "Check your email to confirm.": "Vérifiez vos courriels pour confirmer.",
      "You're already on the list.": "Vous êtes déjà sur la liste.",
      "Choose the phone beta, Whimbrel for teams, or both.": "Choisissez la bêta pour téléphone, Whimbrel pour les équipes, ou les deux.",
      "Sending…": "Envoi…",
      "We couldn't send the confirmation email. Please try again later.": "Nous n’avons pas pu envoyer le courriel de confirmation. Veuillez réessayer plus tard.",
    },
    de: {
      "Enter your name.": "Geben Sie Ihren Namen ein.",
      "Enter a valid email address.": "Geben Sie eine gültige E-Mail-Adresse ein.",
      "Choose Mac or Windows.": "Wählen Sie Mac oder Windows.",
      "Choose iPhone, Android or both.": "Wählen Sie iPhone, Android oder beides.",
      "Choose Mac, Windows or none.": "Wählen Sie Mac, Windows oder keins.",
      "Registering…": "Wird registriert…",
      "Something went wrong. Please try again.": "Etwas ist schiefgelaufen. Bitte versuchen Sie es erneut.",
      "Network error. Check your connection and try again.": "Netzwerkfehler. Prüfen Sie Ihre Verbindung und versuchen Sie es erneut.",
      "Check your email to confirm.": "Bitte bestätigen Sie über den Link in Ihrer E-Mail.",
      "You're already on the list.": "Sie stehen bereits auf der Liste.",
      "Choose the phone beta, Whimbrel for teams, or both.": "Wählen Sie die Handy-Beta, Whimbrel für Teams oder beides.",
      "Sending…": "Wird gesendet…",
      "We couldn't send the confirmation email. Please try again later.": "Wir konnten die Bestätigungs-E-Mail nicht senden. Bitte versuchen Sie es später erneut.",
    },
  };
  function text(s) { return (messages[lang] && messages[lang][s]) || s; }

  // Thank-you page: offer product emails to a registered visitor who isn't opted in yet.
  // The button mails the same double opt-in confirmation as the form's box.
  var updatesAsk = document.querySelector("[data-updates-ask]");
  if (updatesAsk) {
    fetch("/api/email/updates-status", { credentials: "same-origin" })
      .then(function (r) { return r.ok ? r.json() : null; })
      .then(function (data) { if (data && data.opted_in === false) updatesAsk.hidden = false; })
      .catch(function () {});
    var updatesButton = updatesAsk.querySelector("[data-updates-button]");
    var updatesResult = updatesAsk.querySelector("[data-updates-result]");
    var updatesSay = function (message, isError) {
      updatesResult.textContent = text(message);
      updatesResult.classList.toggle("is-error", isError);
      updatesButton.disabled = isError ? false : true;
      updatesButton.hidden = !isError;
    };
    updatesButton.addEventListener("click", function () {
      updatesButton.disabled = true;
      fetch("/api/email/request-updates", { method: "POST", credentials: "same-origin" })
        .then(function (r) { return r.json().catch(function () { return {}; }); })
        .then(function (res) {
          if (res.status === "no_lead") updatesAsk.hidden = true;
          else if (res.status === "sent" || res.status === "too_soon") updatesSay("Check your email to confirm.", false);
          else if (res.status === "already") updatesSay("You're already on the list.", false);
          else updatesSay("Something went wrong. Please try again.", true);
        })
        .catch(function () { updatesSay("Network error. Check your connection and try again.", true); });
    });
  }

  // Spam check on every sign-up form on the page (the release news form and the early
  // access form can share one): one Turnstile script, one widget per form.
  var turnstileLoaded = false;
  document.querySelectorAll("form[data-turnstile-sitekey]").forEach(function (f) {
    var key = f.getAttribute("data-turnstile-sitekey");
    var holder = f.querySelector(".turnstile");
    if (!key || !holder) return;
    holder.className = "turnstile cf-turnstile";
    holder.setAttribute("data-sitekey", key);
    if (turnstileLoaded) return;
    turnstileLoaded = true;
    var s = document.createElement("script");
    s.src = "https://challenges.cloudflare.com/turnstile/v0/api.js";
    s.async = true;
    document.head.appendChild(s);
  });
  function resetTurnstile(f) {
    var holder = f.querySelector(".cf-turnstile");
    if (window.turnstile && holder) { try { window.turnstile.reset(holder); } catch (e) {} }
  }

  // Release news (#1426): one email field. The confirmation email does the rest.
  var newsForm = document.getElementById("news-form");
  if (newsForm) {
    var newsResult = newsForm.querySelector("[data-news-result]");
    var newsButton = newsForm.querySelector('button[type="submit"]');
    var newsSay = function (message, isError) {
      newsResult.textContent = text(message);
      newsResult.classList.toggle("is-error", isError);
    };
    if (params.get("news") === "error") newsSay("Something went wrong. Please try again.", true);
    Object.keys(attribution).forEach(function (k) {
      var input = newsForm.elements.namedItem(k);
      if (input) input.value = attribution[k];
    });
    newsForm.addEventListener("submit", function (event) {
      event.preventDefault();
      var data = {};
      new FormData(newsForm).forEach(function (v, k) { data[k] = v; });
      data.signup_page = location.pathname;
      if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(String(data.email || "").trim())) { newsSay("Enter a valid email address.", true); return; }
      var newsLabel = newsButton.textContent;
      newsButton.disabled = true;
      newsButton.textContent = text("Sending…");
      fetch("/api/news", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(data), credentials: "same-origin" })
        .then(function (r) { return r.json().catch(function () { return { ok: false }; }); })
        .then(function (res) {
          if (res.ok) { newsSay("Check your email to confirm.", false); newsForm.reset(); }
          else newsSay((res.errors && (res.errors.email || res.errors.form)) || "Something went wrong. Please try again.", true);
        })
        .catch(function () { newsSay("Network error. Check your connection and try again.", true); })
        .finally(function () { newsButton.disabled = false; newsButton.textContent = newsLabel; resetTurnstile(newsForm); });
    });
  }

  // The early access form (phone beta and Whimbrel for teams, #1426), also on /mobile-beta/,
  // or a cached older download form: same fields, spam guard and flow.
  var form = document.getElementById("beta-form") || document.getElementById("register-form");
  if (!form) return;

  // The phone and computer questions are only for the beta.
  var betaBox = form.elements.namedItem("wantsBeta");
  var betaFields = form.querySelector("[data-beta-fields]");
  function syncBetaFields() {
    if (!betaBox || !betaFields) return;
    betaFields.hidden = !betaBox.checked;
    betaFields.querySelectorAll("input").forEach(function (i) { i.disabled = !betaBox.checked; });
  }
  if (betaBox) {
    // On the phone beta's own page, the beta box starts ticked.
    if (/\/mobile-beta\/$/.test(location.pathname)) betaBox.checked = true;
    if (params.get("want") === "teams") {
      var teamsBox = form.elements.namedItem("wantsTeams");
      if (teamsBox) teamsBox.checked = true;
    }
    betaBox.addEventListener("change", syncBetaFields);
    syncBetaFields();
  }

  Object.keys(attribution).forEach(function (k) {
    var input = form.elements.namedItem(k);
    if (input) input.value = attribution[k];
  });

  if (platform) {
    // Arriving from a Windows on Arm link (?arch=arm64) picks that choice.
    var choice = platform === "windows" && wantsArm() ? "windows-arm" : platform;
    var radio = form.querySelector('input[name="platform"][value="' + choice + '"], input[name="computer"][value="' + platform + '"]');
    if (radio) radio.checked = true;
  }

  var alertBox = form.querySelector(".form-alert");
  if (params.get("error")) {
    alertBox.textContent = "Please check the form and try again.";
    alertBox.hidden = false;
  }


  function showErrors(errors) {
    form.querySelectorAll(".field-error").forEach(function (el) { el.textContent = ""; });
    form.querySelectorAll("[aria-invalid]").forEach(function (el) { el.removeAttribute("aria-invalid"); });
    alertBox.hidden = true;
    var first = null;
    Object.keys(errors).forEach(function (key) {
      var slot = form.querySelector('.field-error[data-for="' + key + '"]');
      var input = form.elements.namedItem(key);
      if (slot) slot.textContent = errors[key];
      else { alertBox.textContent = errors[key]; alertBox.hidden = false; }
      if (input && input.setAttribute) { input.setAttribute("aria-invalid", "true"); first = first || input; }
      else if (input && input[0]) { first = first || input[0]; }
    });
    if (first && first.focus) first.focus();
  }

  function validate(data) {
    var errors = {};
    if (!String(data.name || "").trim()) errors.name = text("Enter your name.");
    if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(String(data.email || "").trim())) errors.email = text("Enter a valid email address.");
    if (form.elements.namedItem("platform") && data.platform !== "mac" && data.platform !== "windows" && data.platform !== "windows-arm") errors.platform = text("Choose Mac or Windows.");
    var wantsBeta = !betaBox || betaBox.checked;
    if (betaBox && !betaBox.checked && !data.wantsTeams) errors.wants = text("Choose the phone beta, Whimbrel for teams, or both.");
    if (wantsBeta && form.elements.namedItem("phones") && !/^(iphone|android|both)$/.test(data.phones || "")) errors.phones = text("Choose iPhone, Android or both.");
    if (wantsBeta && form.elements.namedItem("computer") && !/^(mac|windows|none)$/.test(data.computer || "")) errors.computer = text("Choose Mac, Windows or none.");
    return errors;
  }

  form.addEventListener("submit", function (event) {
    event.preventDefault();
    var data = {};
    new FormData(form).forEach(function (v, k) { data[k] = v; });
    data.signup_page = location.pathname;
    var errors = validate(data);
    if (Object.keys(errors).length) { showErrors(errors); return; }
    showErrors({});

    var button = form.querySelector('button[type="submit"]');
    var label = button.textContent;
    button.setAttribute("aria-busy", "true");
    button.textContent = text("Registering…");

    fetch(form.getAttribute("action"), {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(data),
      credentials: "same-origin",
    })
      .then(function (r) { return r.json().catch(function () { return { ok: false, errors: { form: text("Something went wrong. Please try again.") } }; }); })
      .then(function (res) {
        if (res.ok) {
          if (window.gtag && data.platform) window.gtag("event", "generate_lead", { platform: data.platform });
          location.href = localePrefix + res.next;
          return;
        }
        showErrors(res.errors || { form: text("Something went wrong. Please try again.") });
        resetTurnstile(form);
      })
      .catch(function () { showErrors({ form: text("Network error. Check your connection and try again.") }); })
      .finally(function () {
        button.removeAttribute("aria-busy");
        button.textContent = label;
      });
  });
})();

// Share block: copy the message. Without script the button stays hidden and the
// message is plain text to select.
(function () {
  "use strict";
  var block = document.querySelector("[data-share]");
  if (!block) return;
  var button = block.querySelector("[data-share-button]");
  var message = block.querySelector("[data-share-message]");
  var status = block.querySelector("[data-share-status]");
  if (!button || !message || !status) return;
  button.hidden = false;
  button.addEventListener("click", function () {
    var done = function (ok) {
      status.textContent = block.getAttribute(ok ? "data-copied" : "data-failed") || "";
      status.classList.toggle("is-error", !ok);
    };
    var fallback = function () {
      try {
        var range = document.createRange();
        range.selectNodeContents(message);
        var sel = getSelection();
        sel.removeAllRanges();
        sel.addRange(range);
        done(document.execCommand("copy"));
      } catch (e) { done(false); }
    };
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(message.textContent.trim()).then(function () { done(true); }, fallback);
    } else fallback();
  });
})();
