// prepaper: small progressive enhancements. Every feature works without JavaScript.
(function () {
  "use strict";

  function csrf() {
    var m = document.querySelector('meta[name="csrf-token"]');
    return m ? m.content : "";
  }

  document.querySelectorAll(".copyable").forEach(function (box) {
    var code = box.querySelector("code");
    var status = box.querySelector('[role="status"]');
    var button = box.querySelector("button");
    button.hidden = false;
    button.addEventListener("click", async function () {
      status.textContent = "";
      try {
        await navigator.clipboard.writeText(code.textContent);
        status.textContent = "Copied.";
      } catch {
        window.getSelection().selectAllChildren(code);
        status.textContent = "Couldn’t copy automatically. Copy the selected text manually.";
      }
    });
  });

  // Confirmation for destructive forms.
  document.addEventListener("submit", function (ev) {
    var form = ev.target;
    var by = ev.submitter;
    var msg = (by && by.getAttribute("data-confirm")) || form.getAttribute("data-confirm");
    if (msg && !window.confirm(msg)) {
      ev.preventDefault();
    }
  }, true);

  // "Interested" toggles without a page reload.
  document.addEventListener("submit", function (ev) {
    var form = ev.target;
    if (!form.classList.contains("interest") || ev.defaultPrevented) return;
    ev.preventDefault();
    var btn = form.querySelector("button");
    btn.disabled = true;
    fetch(form.action, {
      method: "POST",
      headers: { "Accept": "application/json", "Content-Type": "application/x-www-form-urlencoded" },
      body: "csrf=" + encodeURIComponent(csrf()),
      credentials: "same-origin"
    }).then(function (r) {
      if (!r.ok) throw new Error("HTTP " + r.status);
      return r.json();
    }).then(function (d) {
      // Update every button for this announcement on the page.
      var id = form.getAttribute("data-paper");
      document.querySelectorAll('form.interest[data-paper="' + id + '"] button').forEach(function (b) {
        b.classList.toggle("on", d.on);
        b.setAttribute("aria-pressed", d.on ? "true" : "false");
        b.querySelector(".count").textContent = d.count > 0 ? " " + d.count : "";
      });
    }).catch(function () {
      form.submit();
    }).finally(function () {
      btn.disabled = false;
    });
  });

  // Autocomplete for fields marked data-suggest="<kind>": a list under the
  // field, filled from /api/suggest/<kind>. With data-multi the field holds a
  // comma-separated list and only the item at the caret is completed.
  // ARIA combobox pattern; without JavaScript the field stays a plain input.
  var sug = { input: null, box: null, items: [], active: -1, timer: 0, seq: 0, cache: {}, quiet: false };

  function sugPrepare(input) {
    if (input.hasAttribute("role")) return;
    if (!sug.box) {
      sug.box = document.createElement("ul");
      sug.box.id = "suggest-box";
      sug.box.className = "suggest";
      sug.box.setAttribute("role", "listbox");
      sug.box.hidden = true;
      document.body.appendChild(sug.box);
      // mousedown, not click: the field keeps the focus.
      sug.box.addEventListener("mousedown", function (ev) {
        var li = ev.target.closest("li");
        ev.preventDefault();
        if (li) sugAccept(+li.getAttribute("data-i"));
      });
    }
    input.setAttribute("role", "combobox");
    input.setAttribute("aria-autocomplete", "list");
    input.setAttribute("aria-expanded", "false");
    input.setAttribute("aria-controls", "suggest-box");
    input.setAttribute("autocomplete", "off");
  }

  // The item being typed: the whole value, or with data-multi the part
  // between the commas around the caret (text = up to the caret).
  function sugToken(input) {
    var v = input.value;
    var caret = input.selectionStart == null ? v.length : input.selectionStart;
    if (!input.hasAttribute("data-multi")) return { start: 0, end: v.length, text: v };
    var start = v.lastIndexOf(",", caret - 1) + 1;
    var end = v.indexOf(",", caret);
    if (end < 0) end = v.length;
    return { start: start, end: end, text: v.slice(start, caret) };
  }

  function sugClose() {
    if (!sug.box || sug.box.hidden) return;
    sug.box.hidden = true;
    sug.items = [];
    sug.active = -1;
    if (sug.input) {
      sug.input.setAttribute("aria-expanded", "false");
      sug.input.removeAttribute("aria-activedescendant");
    }
  }

  function sugFetch(input) {
    var q = sugToken(input).text.trim();
    var seq = ++sug.seq;
    if (!q) return sugClose();
    var kind = input.getAttribute("data-suggest");
    var key = kind + "\n" + q.toLowerCase();
    if (!sug.cache[key]) {
      sug.cache[key] = fetch("/api/suggest/" + kind + "?q=" + encodeURIComponent(q), { credentials: "same-origin" })
        .then(function (r) { return r.ok ? r.json() : []; })
        .catch(function () { delete sug.cache[key]; return []; });
    }
    sug.cache[key].then(function (list) {
      if (seq !== sug.seq || document.activeElement !== input) return;
      // With a list, leave out what is already in it.
      var taken = {};
      if (input.hasAttribute("data-multi")) {
        input.value.split(",").forEach(function (t) { taken[t.trim().toLowerCase()] = true; });
      }
      sugShow(input, list.filter(function (s) { return !taken[s.value.toLowerCase()] && s.value !== q; }));
    });
  }

  function sugShow(input, list) {
    sug.input = input;
    sug.items = list;
    sug.active = -1;
    if (!list.length) return sugClose();
    var box = sug.box;
    box.className = "suggest suggest-" + input.getAttribute("data-suggest");
    box.textContent = "";
    list.forEach(function (s, i) {
      var li = document.createElement("li");
      li.id = "suggest-" + i;
      li.setAttribute("role", "option");
      li.setAttribute("aria-selected", "false");
      li.setAttribute("data-i", i);
      var l = document.createElement("span");
      l.className = "label";
      l.textContent = s.label;
      li.appendChild(l);
      if (s.hint) {
        var h = document.createElement("span");
        h.className = "hint";
        h.textContent = s.hint;
        li.appendChild(h);
      }
      box.appendChild(li);
    });
    box.hidden = false;
    var r = input.getBoundingClientRect();
    box.style.minWidth = r.width + "px";
    var left = Math.max(4, Math.min(r.left, document.documentElement.clientWidth - box.offsetWidth - 4));
    box.style.left = (left + window.scrollX) + "px";
    box.style.top = (r.bottom + window.scrollY + 2) + "px";
    input.setAttribute("aria-expanded", "true");
  }

  function sugMove(d) {
    var n = sug.items.length;
    if (!n) return;
    sug.active = sug.active < 0 ? (d > 0 ? 0 : n - 1) : (sug.active + d + n) % n;
    Array.prototype.forEach.call(sug.box.children, function (li, i) {
      li.setAttribute("aria-selected", i === sug.active ? "true" : "false");
    });
    var li = sug.box.children[sug.active];
    li.scrollIntoView({ block: "nearest" });
    sug.input.setAttribute("aria-activedescendant", li.id);
  }

  function sugAccept(i) {
    var input = sug.input, s = sug.items[i];
    if (!input || !s) return;
    if (input.hasAttribute("data-multi")) {
      var t = sugToken(input), v = input.value;
      var head = v.slice(0, t.start) + (t.start > 0 ? " " : "") + s.value;
      // At the end of the list, start the next item.
      var tail = v.slice(t.end) || ", ";
      input.value = head + tail;
      var caret = head.length + (v.slice(t.end) ? 0 : 2);
      input.setSelectionRange(caret, caret);
    } else {
      input.value = s.value;
    }
    sugClose();
    // Let other scripts (the editor) see the change, without suggesting again.
    sug.quiet = true;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    sug.quiet = false;
  }

  document.addEventListener("focusin", function (ev) {
    if (ev.target.matches && ev.target.matches("input[data-suggest]")) sugPrepare(ev.target);
  });
  document.addEventListener("focusout", function (ev) {
    if (ev.target === sug.input) sugClose();
  });
  document.addEventListener("input", function (ev) {
    var input = ev.target;
    if (sug.quiet || !input.matches || !input.matches("input[data-suggest]")) return;
    sugPrepare(input);
    clearTimeout(sug.timer);
    sug.timer = setTimeout(function () { sugFetch(input); }, 120);
  });
  document.addEventListener("keydown", function (ev) {
    var input = ev.target;
    if (!input.matches || !input.matches("input[data-suggest]")) return;
    var open = sug.box && !sug.box.hidden && sug.input === input;
    if (ev.key === "ArrowDown" || ev.key === "ArrowUp") {
      if (open) sugMove(ev.key === "ArrowDown" ? 1 : -1);
      else sugFetch(input);
      ev.preventDefault();
    } else if (ev.key === "Enter" && open && sug.active >= 0) {
      ev.preventDefault();
      sugAccept(sug.active);
    } else if (ev.key === "Escape" && open) {
      ev.preventDefault();
      sugClose();
    }
  });
  window.addEventListener("resize", sugClose);

  // Abstract previews: CSS shows two lines; those actually cut off get a "more" button.
  function markPreviews() {
    document.querySelectorAll(".abstract-preview:not(.open)").forEach(function (el) {
      var cut = el.scrollHeight > el.clientHeight + 1;
      var btn = el.querySelector(":scope > button.more");
      el.classList.toggle("cut", cut);
      if (cut && !btn) {
        btn = document.createElement("button");
        btn.type = "button";
        btn.className = "link more";
        btn.textContent = "more";
        btn.setAttribute("aria-expanded", "false");
        btn.setAttribute("aria-controls", el.id);
        el.appendChild(btn);
      } else if (!cut && btn) {
        btn.remove();
      }
    });
  }
  function setOpen(el, open) {
    el.classList.toggle("open", open);
    var btn = el.querySelector("button.more");
    btn.textContent = open ? "less" : "more";
    btn.setAttribute("aria-expanded", open ? "true" : "false");
    // Expanded, "less" ends the last paragraph, flush right; collapsed,
    // "more" sits over the end of the second line (see app.css).
    var last = btn.previousElementSibling;
    if (open && last && last.tagName === "P") {
      last.appendChild(btn);
    } else if (!open && btn.parentNode !== el) {
      el.appendChild(btn);
    }
    if (!open) markPreviews();
  }
  // Cross-lists on the Edit page: a choice in the "Add a cross-list…" menu
  // becomes a row of its own with a remove button; the menu stays for the
  // next one, up to the maximum.
  function crossRows(box) {
    var rows = box.querySelectorAll(".cross-row").length;
    box.querySelector(".cross-add").hidden = rows >= +box.getAttribute("data-max");
  }
  document.addEventListener("change", function (ev) {
    var add = ev.target.closest && ev.target.closest(".cross-add");
    if (!add || !ev.target.value) return;
    var box = add.parentNode;
    var taken = [].some.call(box.querySelectorAll(".cross-row select"), function (s) { return s.value === ev.target.value; });
    if (taken || box.querySelectorAll(".cross-row").length >= +box.getAttribute("data-max")) {
      ev.target.value = "";
      return;
    }
    var row = document.createElement("div");
    row.className = "cross-row";
    var sel = ev.target.cloneNode(true);
    sel.value = ev.target.value;
    sel.options[0].text = "None";
    var rm = document.createElement("button");
    rm.type = "button";
    rm.className = "link";
    rm.setAttribute("data-remove-row", "");
    rm.textContent = "remove";
    row.appendChild(sel);
    row.appendChild(document.createTextNode(" "));
    row.appendChild(rm);
    box.insertBefore(row, add);
    ev.target.value = "";
    crossRows(box);
  });
  document.addEventListener("click", function (ev) {
    var b = ev.target.closest && ev.target.closest("[data-remove-row]");
    if (!b) return;
    var box = b.closest(".cross-lists");
    b.closest(".cross-row").remove();
    crossRows(box);
    box.querySelector(".cross-add select").focus();
  });
  // Menus that show a short label when closed (widgets::category_select).
  document.addEventListener("change", function (ev) {
    var s = ev.target;
    var box = s.closest && s.closest(".short-select");
    if (!box || s.classList.contains("shown")) return;
    var o = s.options[s.selectedIndex];
    box.querySelector("select.shown").options[0].text = (o && o.getAttribute("data-short")) || "";
  });
  // "Cancel" in a form opened by "+ Add …" or "Edit" (details.add-item):
  // set its fields back (to data-reset: the stored item, or empty) and close it.
  document.addEventListener("click", function (ev) {
    var b = ev.target.closest && ev.target.closest("[data-cancel]");
    var d = b && b.closest("details");
    if (!d) return;
    d.querySelectorAll("input, textarea, select").forEach(function (el) {
      if (el.type === "hidden") return;
      if (el.type === "checkbox" || el.type === "radio") el.checked = false;
      else if (el.hasAttribute("data-reset")) el.value = el.getAttribute("data-reset");
      else if (el.tagName !== "SELECT") el.value = "";
    });
    d.open = false;
    d.querySelector("summary").focus();
  });
  // Opening one starts in its first field. ("toggle" does not bubble.)
  document.addEventListener("toggle", function (ev) {
    var d = ev.target;
    if (!(d.matches && d.matches("details.add-item") && d.open)) return;
    var f = d.querySelector("input:not([type=hidden]):not([type=checkbox]), textarea");
    if (f) f.focus();
  }, true);
  document.addEventListener("click", function (ev) {
    var el = ev.target.closest && ev.target.closest(".abstract-preview.cut");
    if (!el) return;
    if (ev.target.closest("button.more")) {
      setOpen(el, !el.classList.contains("open"));
    } else if (!el.classList.contains("open") && !ev.target.closest("a") && window.getSelection().isCollapsed) {
      // A click on the preview text expands it (not on a link, not when selecting text).
      setOpen(el, true);
    }
  });
  if (document.querySelector(".abstract-preview")) {
    markPreviews();
    // Line breaks change once the web fonts are in, and with the window width.
    if (document.fonts) document.fonts.ready.then(markPreviews);
    var pending = 0;
    window.addEventListener("resize", function () {
      clearTimeout(pending);
      pending = setTimeout(markPreviews, 150);
    });
  }
})();

// Invite and claim secrets live in the fragment so they stay out of request URLs.
(function () {
  if (location.pathname !== "/invite" && location.pathname !== "/claim") return;
  var key = "prepaper-link:" + location.pathname;
  var field = document.querySelector("[data-link-token]");
  var signIn = document.querySelector("[data-link-sign-in]");

  // Keep the two kinds of links separate across a sign-in redirect. The
  // registration form returned by POST /claim already has its reviewed token.
  var token = (field && field.defaultValue) || location.hash.slice(1);
  if (!signIn) {
    token = token || sessionStorage.getItem(key) || "";
    sessionStorage.removeItem(key);
  }
  if (!field) return;
  if (!/^[A-Za-z0-9_-]{43}$/.test(token)) token = "";
  field.value = token;
  if (signIn && token) {
    // The header's Sign in link should return to the same invitation or claim.
    document.querySelectorAll('[data-link-sign-in], header.site a[href="/login"]').forEach(function (link) {
      link.href = signIn.href;
      link.addEventListener("click", function () {
        sessionStorage.setItem(key, token);
      });
    });
  }
})();
