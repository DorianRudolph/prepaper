// prepaper announcement editor.
//
// The Markdown source with YAML frontmatter is the single source of truth.
// Editing the source sends it to the server, which parses it and returns the
// structured document for the form. Editing the form sends the structured
// document, and the server returns the canonical source. Each sync also
// validates, renders the preview and saves the draft.
(function () {
  "use strict";

  var dataEl = document.getElementById("editor-data");
  if (!dataEl) return;
  var data = JSON.parse(dataEl.textContent);

  var $ = function (id) { return document.getElementById(id); };
  var editor = $("editor"), srcTa = $("source"), bibTa = $("bib"), formRoot = $("form-root");
  var preview = $("preview"), diagBox = $("diagnostics"), status = $("save-status");
  var submitBtn = $("submit-btn"), submitForm = $("submit-form");
  var submitOpen = $("submit-open"), confirms = $("confirms"), confirmMsg = $("confirm-msg");
  var agree = $("agree");
  var agreeBox = agree && agree.querySelector("input");
  var confirmBoxes = confirms ? Array.prototype.slice.call(confirms.querySelectorAll("input[type=checkbox]")) : [];
  var submitLabel = submitBtn ? submitBtn.textContent : "";
  // Shown above the tabs' content while the author is removing themselves.
  var removalBox = h("div", { id: "removal", class: "banner removal", hidden: true });
  diagBox.parentNode.insertBefore(removalBox, diagBox);

  var state = {
    front: null, me: null, body: "", diags: [], figures: data.figures || [],
    lastEdited: "source", inflight: null, again: false, timer: null, dirty: false, parseOk: true,
    canSubmit: false,
    // Set while the author has taken themselves out of the author list: the
    // submission is then the latest version without them, and nothing else.
    removal: null,
    // Messages appear in the form only for parts the author has edited, and
    // for everything once they try to submit.
    touched: {}, showAll: false, moreOpen: false
  };

  function csrf() {
    var m = document.querySelector('meta[name="csrf-token"]');
    return m ? m.content : "";
  }

  // ---------------------------------------------------------------- helpers

  function h(tag, attrs) {
    var el = document.createElement(tag);
    if (attrs) {
      Object.keys(attrs).forEach(function (k) {
        var v = attrs[k];
        if (v === null || v === undefined || v === false) return;
        if (k === "class") el.className = v;
        else if (k === "text") el.textContent = v;
        else if (k.slice(0, 2) === "on") el.addEventListener(k.slice(2), v);
        else if (k === "value") el.value = v;
        else if (k === "checked") el.checked = !!v;
        else el.setAttribute(k, v === true ? "" : v);
      });
    }
    for (var i = 2; i < arguments.length; i++) {
      var c = arguments[i];
      if (c === null || c === undefined || c === false) continue;
      if (Array.isArray(c)) c.forEach(function (x) { if (x) el.appendChild(typeof x === "string" ? document.createTextNode(x) : x); });
      else el.appendChild(typeof c === "string" ? document.createTextNode(c) : c);
    }
    return el;
  }

  // Mirror of doc::effective_len on the server.
  function effLen(s) {
    var n = 0, inMath = false, prevSpace = false;
    for (var i = 0; i < s.length; i++) {
      var c = s[i];
      if (c === "\\") {
        var d = s[i + 1];
        if (d === "$" && !inMath) { i++; n++; prevSpace = false; continue; }
        if (d && /[A-Za-z]/.test(d)) {
          i++;
          while (i + 1 < s.length && /[A-Za-z]/.test(s[i + 1])) i++;
          n++; prevSpace = false; continue;
        }
      }
      if (c === "$") { inMath = !inMath; continue; }
      if (inMath) {
        if ("{}^_".indexOf(c) < 0 && !/\s/.test(c)) n++;
      } else if (/\s/.test(c)) {
        if (!prevSpace) n++;
        prevSpace = true; continue;
      } else n++;
      prevSpace = false;
    }
    return n;
  }

  function getPath(obj, path) {
    return path.split(".").reduce(function (o, k) { return o == null ? undefined : o[k]; }, obj);
  }

  function setPath(obj, path, value) {
    var keys = path.split(".");
    var o = obj;
    for (var i = 0; i < keys.length - 1; i++) {
      if (o[keys[i]] == null) o[keys[i]] = /^\d+$/.test(keys[i + 1]) ? [] : {};
      o = o[keys[i]];
    }
    o[keys[keys.length - 1]] = value;
  }

  // ------------------------------------------------------------------- tabs

  editor.classList.add("js-tabs");
  var tabs = document.querySelectorAll("#editor-tabs a");
  function showTab(name) {
    if (name === "source" && state.lastEdited === "form") flush();
    tabs.forEach(function (a) { a.classList.toggle("active", a.getAttribute("data-tab") === name); });
    ["form", "source", "bib", "figures"].forEach(function (t) { $("tab-" + t).classList.toggle("active", t === name); });
    var isPreview = name === "preview";
    $("tab-preview").classList.toggle("active", isPreview);
    editor.classList.toggle("show-preview", isPreview);
    diagBox.hidden = name === "form" || name === "preview";
    if (name === "form" && state.front && !formRoot.querySelector("fieldset")) renderForm();
    try { history.replaceState(null, "", "#" + name); } catch (e) { /* ignore */ }
  }
  tabs.forEach(function (a) {
    a.addEventListener("click", function (ev) { ev.preventDefault(); showTab(a.getAttribute("data-tab")); });
  });

  // ------------------------------------------------------------------- sync

  function schedule(kind, delay) {
    state.lastEdited = kind;
    state.dirty = true;
    status.textContent = "editing…";
    status.classList.remove("error");
    clearTimeout(state.timer);
    state.timer = setTimeout(sync, delay === undefined ? 450 : delay);
  }

  function flush() {
    clearTimeout(state.timer);
    if (state.dirty || state.inflight) return sync();
    return Promise.resolve();
  }

  function sync() {
    if (state.inflight) {
      state.again = true;
      return state.inflight;
    }
    clearTimeout(state.timer);
    var kind = state.lastEdited;
    var payload = { bib: bibTa.value };
    if (kind === "form" && state.front) {
      payload.front = state.front;
      payload.body = state.body;
    } else {
      payload.source = srcTa.value;
    }
    state.dirty = false;
    status.textContent = "saving…";
    state.inflight = fetch("/api/drafts/" + data.draft_id + "/sync", {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-CSRF-Token": csrf() },
      body: JSON.stringify(payload),
      credentials: "same-origin"
    }).then(function (r) {
      return r.json().then(function (d) {
        if (!r.ok) throw new Error(d.error || ("HTTP " + r.status));
        return d;
      });
    }).then(function (d) {
      apply(d, kind);
      status.textContent = state.dirty ? "editing…" : "saved " + d.saved_at;
    }).catch(function (e) {
      state.dirty = true;
      status.textContent = "not saved — " + e.message;
      status.classList.add("error");
    }).then(function () {
      state.inflight = null;
      if (state.again) {
        state.again = false;
        return sync();
      }
    });
    return state.inflight;
  }

  function apply(d, kind) {
    if (kind === "form" && !state.dirty) srcTa.value = d.source;
    if (d.front) {
      state.parseOk = true;
      if (kind !== "form") {
        state.front = d.front;
        state.body = d.body;
        renderForm();
      } else if (!state.front) {
        state.front = d.front;
        state.body = d.body;
      }
    } else {
      state.parseOk = false;
      renderForm();
    }
    preview.innerHTML = d.preview || '<p class="muted">Fix the errors in the source to see a preview.</p>';
    state.diags = d.diags || [];
    state.canSubmit = !!d.can_submit;
    state.removal = d.removal || null;
    updateRemoval();
    updateAgree();
    renderDiags();
    annotateForm();
  }

  // Before submitting, the submitter confirms the rules, the license and,
  // with co-authors, their agreement. With a single author there is nobody
  // to ask, and removing oneself changes nothing else, so needs none of it.
  var lastAuthorList;
  function updateAgree() {
    if (!confirms || !state.front) return;
    var removing = !!state.removal;
    var authors = state.front.authors || [];
    var names = JSON.stringify(authors.map(function (author) { return author.name; }));
    // A declaration for the previous list does not cover a newly added co-author.
    if (names !== lastAuthorList) agreeBox.checked = false;
    lastAuthorList = names;
    var many = !removing && authors.length > 1;
    confirms.hidden = removing;
    agree.hidden = !many;
    confirmBoxes.forEach(function (b) { b.required = !removing && (b !== agreeBox || many); });
    showConfirmError(false);
  }

  function missingConfirm() {
    for (var i = 0; i < confirmBoxes.length; i++) {
      if (confirmBoxes[i].required && !confirmBoxes[i].checked) return confirmBoxes[i];
    }
    return null;
  }

  // Our own message instead of the browser's validation bubble.
  function showConfirmError(on) {
    if (!confirmMsg) return;
    confirmMsg.hidden = !on;
    confirmBoxes.forEach(function (b) {
      if (on && b.required && !b.checked) {
        b.setAttribute("aria-invalid", "true");
        b.setAttribute("aria-describedby", "confirm-msg");
      } else {
        b.removeAttribute("aria-invalid");
        b.removeAttribute("aria-describedby");
      }
    });
  }
  confirmBoxes.forEach(function (b) {
    b.addEventListener("change", function () { if (!confirmMsg.hidden) showConfirmError(!!missingConfirm()); });
  });

  // Removing oneself grays out everything else: the submission will be the
  // latest version without the author, whatever else the draft contains.
  function updateRemoval() {
    var r = state.removal;
    removalBox.hidden = !r;
    formRoot.inert = !!r;
    $("tab-figures").inert = !!r;
    [formRoot, srcTa, bibTa, $("tab-figures")].forEach(function (el) { el.classList.toggle("locked", !!r); });
    srcTa.readOnly = bibTa.readOnly = !!r;
    if (submitBtn) submitBtn.textContent = r ? "Submit without me" : submitLabel;
    if (submitOpen) submitOpen.textContent = (r ? "Submit without me" : submitLabel) + "…";
    removalBox.innerHTML = "";
    if (!r) return;
    removalBox.appendChild(h("p", null,
      h("strong", { text: "You removed yourself from the author list." }), " ",
      (r.pending ? "Submitting replaces the pending version " + r.version : "Submitting creates version " + r.version) +
        " without your byline. You will still be credited as the submitter. Other edits in this draft are left out." +
        (r.version > 1 ? " Earlier versions keep your name. You can also " : ""),
      r.version > 1 ? h("a", { href: "/account/delete#remove-name", text: "remove your name from every version" }) : null,
      r.version > 1 ? "." : null));
    state.diags.forEach(function (d) {
      removalBox.appendChild(h("p", { class: d.level === "error" ? "err" : "warn" }, msg(d.message)));
    });
    removalBox.appendChild(h("button", { type: "button", text: "Undo", onclick: undoRemoval }));
  }

  function undoRemoval() {
    var r = state.removal;
    if (!r || !state.front) return;
    state.front.authors.splice(Math.min(r.index, state.front.authors.length), 0, r.me);
    state.removal = null;
    updateRemoval();
    updateAgree();
    renderForm();
    schedule("form", 0);
  }

  srcTa.addEventListener("input", function () { schedule("source"); });
  bibTa.addEventListener("input", function () { schedule(state.lastEdited === "form" ? "form" : "source"); });
  document.addEventListener("keydown", function (ev) {
    if ((ev.metaKey || ev.ctrlKey) && ev.key === "s") { ev.preventDefault(); flush(); }
  });
  window.addEventListener("beforeunload", function (ev) {
    if (state.dirty || state.inflight) { ev.preventDefault(); ev.returnValue = ""; }
  });
  if (submitForm) {
    submitForm.noValidate = true;
    submitForm.addEventListener("submit", function (ev) {
      if (submitForm.getAttribute("data-flushed")) return;
      ev.preventDefault();
      flush().then(function () {
        // Checked after saving: the author list may have changed meanwhile.
        var missing = missingConfirm();
        showConfirmError(!!missing);
        // Problems in the draft itself are shown in the editor, not over it.
        if (!state.canSubmit) $("submit-box").open = false;
        if (!state.canSubmit && state.removal) {
          removalBox.scrollIntoView({ block: "center", behavior: "smooth" });
          return;
        }
        if (!state.canSubmit) {
          // Show every message, then the first one that needs attention.
          state.showAll = true;
          renderDiags();
          if (state.parseOk && state.front) {
            showTab("form");
            annotateForm();
            var first = formRoot.querySelector(".ferr, .top-msgs .fwarn, .top-msgs .ferr");
            if (first) first.scrollIntoView({ block: "center", behavior: "smooth" });
          } else {
            showTab("source");
            diagBox.scrollIntoView({ behavior: "smooth" });
          }
          return;
        }
        if (missing) { missing.focus(); return; }
        submitForm.setAttribute("data-flushed", "1");
        submitForm.submit();
      });
    });
  }

  // ------------------------------------------------------------ diagnostics

  function fieldToPath(f) {
    return f.replace(/\[(\d+)\]/g, ".$1");
  }

  // The part of the form a path belongs to: a list item ("authors.1") or a
  // top-level field ("title", "ai_disclosure").
  function scopeOf(path) {
    var k = path.split(".");
    return k.length > 1 && /^\d+$/.test(k[1]) ? k[0] + "." + k[1] : k[0];
  }

  function touch(path) { state.touched[scopeOf(path)] = true; }

  function visible(d) {
    return state.showAll || !!state.touched[scopeOf(fieldToPath(d.field))];
  }

  // Message text with `backticked` parts as code.
  function msg(text) {
    return text.split("`").map(function (part, i) { return i % 2 ? h("code", { text: part }) : part; });
  }

  function renderDiags() {
    diagBox.innerHTML = "";
    if (!state.diags.length || state.removal) return;
    var errors = state.diags.filter(function (d) { return d.level === "error"; }).length;
    var warnings = state.diags.length - errors;
    var list = h("ul", { class: "diags" });
    state.diags.forEach(function (d) {
      list.appendChild(h("li", {
        class: d.level + " clickable",
        title: "Show in form",
        onclick: function () { touch(fieldToPath(d.field)); annotateForm(); focusField(fieldToPath(d.field)); }
      }, h("span", { class: "field", text: d.field }), msg(d.message)));
    });
    var parts = [];
    if (errors) parts.push(errors + " error" + (errors === 1 ? "" : "s"));
    if (warnings) parts.push(warnings + " warning" + (warnings === 1 ? "" : "s"));
    diagBox.appendChild(h("details", { open: state.showAll || null },
      h("summary", { class: "small " + (errors ? "err" : "muted"), text: parts.join(", ") }),
      list));
  }

  function focusField(path) {
    if (path === "bib") { showTab("bib"); bibTa.focus(); return; }
    if (path === "source" || !state.parseOk) { showTab("source"); srcTa.focus(); return; }
    if (path === "figures") { showTab("figures"); return; }
    showTab("form");
    var p = path;
    while (p) {
      var el = formRoot.querySelector('[data-path="' + p + '"]');
      if (el) { openMore(el); el.scrollIntoView({ block: "center", behavior: "smooth" }); if (el.focus) el.focus(); return; }
      p = p.indexOf(".") >= 0 ? p.slice(0, p.lastIndexOf(".")) : "";
    }
    var fs = formRoot.querySelector('[data-section="' + path.split(".")[0] + '"]');
    if (fs) { openMore(fs); fs.scrollIntoView({ block: "start", behavior: "smooth" }); }
  }

  function openMore(el) {
    var more = el.closest("details.more");
    if (more && !more.open) { more.open = true; state.moreOpen = true; }
  }

  function annotateForm() {
    formRoot.querySelectorAll(".ferr, .fwarn").forEach(function (e) { e.remove(); });
    formRoot.querySelectorAll(".has-error").forEach(function (e) { e.classList.remove("has-error"); });
    if (state.removal) return;
    var top = formRoot.querySelector(".top-msgs");
    state.diags.forEach(function (d) {
      var path = fieldToPath(d.field);
      var p = path, target = null;
      while (p && !target) {
        target = formRoot.querySelector('[data-path="' + p + '"]');
        if (!target) p = p.indexOf(".") >= 0 ? p.slice(0, p.lastIndexOf(".")) : "";
      }
      var section = formRoot.querySelector('[data-section="' + path.split(".")[0] + '"]');
      var note = h("span", { class: d.level === "error" ? "ferr" : "fwarn" }, msg(d.message));
      if (!target && !section) {
        // Not about a form field (the account, the bibliography, figures): always shown.
        if (top) top.appendChild(note);
        return;
      }
      if (!visible(d)) return;
      var field = target ? target.closest(".field") : null;
      if (d.level === "error" && field) field.classList.add("has-error");
      // In a list row, messages go below the row so the inputs stay aligned.
      var row = target ? target.closest(".listrow") : null;
      if (row) {
        row.querySelector(".msgs").appendChild(note);
        return;
      }
      (field || section).appendChild(note);
      openMore(field || section);
    });
  }

  // ------------------------------------------------------------------- form

  function changed() { schedule("form"); }

  function input(path, opts) {
    opts = opts || {};
    var v = path === "body" ? state.body : getPath(state.front, path);
    var tag = opts.multiline ? "textarea" : "input";
    var el = h(tag, {
      "data-path": path,
      type: opts.multiline ? null : (opts.type || "text"),
      rows: opts.rows || null,
      placeholder: opts.placeholder || null,
      class: opts.cls || null,
      spellcheck: opts.spellcheck === false ? "false" : null,
      // Autocomplete (app.js).
      "data-suggest": opts.suggest || null,
      "data-multi": !!(opts.suggest && opts.list),
      value: v == null ? "" : (Array.isArray(v) ? v.join(", ") : String(v))
    });
    el.addEventListener("input", function () {
      var val = el.value;
      if (opts.list) val = val.split(",").map(function (s) { return s.trim(); }).filter(Boolean);
      else if (opts.optional && val.trim() === "") val = null;
      if (path === "body") state.body = val;
      else setPath(state.front, path, val);
      touch(path);
      if (opts.oninput) opts.oninput(val);
      changed();
    });
    return el;
  }

  function select(path, options, onchange) {
    var v = getPath(state.front, path);
    var el = h("select", { "data-path": path });
    options.forEach(function (o) {
      if (o.group) {
        var g = h("optgroup", { label: o.group });
        o.items.forEach(function (it) { g.appendChild(h("option", { value: it[0], text: it[0] + " – " + it[1] })); });
        el.appendChild(g);
      } else {
        el.appendChild(h("option", { value: o[0], text: o[1] }));
      }
    });
    el.value = v == null ? "" : v;
    if (path === "manuscript.status" && el.selectedIndex < 0) {
      el.prepend(h("option", { value: "", disabled: true, selected: true, text: "Choose a status" }));
    }
    el.addEventListener("change", function () {
      setPath(state.front, path, el.value);
      touch(path);
      if (onchange) onchange(el.value);
      changed();
    });
    return el;
  }

  function field(label, control) {
    return h("label", { class: "field" }, h("span", { class: "lbl", text: label }), control);
  }

  var categoryOptions = (function () {
    var groups = [], byName = {};
    data.categories.forEach(function (c) {
      var g = byName[c[2]];
      if (!g) { g = byName[c[2]] = { group: c[2], items: [] }; groups.push(g); }
      g.items.push([c[0], c[1]]);
    });
    return groups;
  })();

  // A repeatable list of objects at `key` in the frontmatter.
  function listEditor(key, label, make, renderRow, opts) {
    opts = opts || {};
    var arr = state.front[key] || (state.front[key] = []);
    var box = h("div", { "data-path": key });
    arr.forEach(function (item, i) {
      var row = h("div", { class: "listrow" + (opts.rowClass ? " " + opts.rowClass : "") });
      renderRow(row, key + "." + i, item, i);
      row.appendChild(h("div", { class: "msgs" }));
      var controls = h("span", { class: "remove" });
      function moveButton(to, title, arrow) {
        controls.appendChild(h("button", { type: "button", class: "link", title: title, "aria-label": title, text: arrow, onclick: function () {
          arr.splice(to, 0, arr.splice(i, 1)[0]);
          renderForm();
          changed();
        } }));
      }
      if (opts.reorder && i > 0) moveButton(i - 1, "Move up", "↑");
      if (opts.reorder && i + 1 < arr.length) moveButton(i + 1, "Move down", "↓");
      if (!opts.canRemove || opts.canRemove(item)) {
        controls.appendChild(h("button", { type: "button", class: "link", text: opts.removeLabel || "remove", onclick: function () {
          arr.splice(i, 1); renderForm(); changed();
        } }));
      }
      row.appendChild(controls);
      box.appendChild(row);
    });
    if (make) box.appendChild(h("button", { type: "button", class: "add", text: "+ " + label, onclick: function () {
      arr.push(make()); renderForm(); changed();
      var inputs = box.parentNode && formRoot.querySelectorAll('[data-path^="' + key + "." + (arr.length - 1) + '."]');
      if (inputs && inputs.length) inputs[0].focus();
    } }));
    return box;
  }

  function authorRows() {
    var authors = state.front.authors;
    // Keep the same row through moves, even if a co-author temporarily has
    // the same name. Loading the source creates a new set of author objects.
    if (!state.me || !authors.includes(state.me)) {
      var matches = authors.filter(function (a) { return a.name === data.byline; });
      state.me = matches.length === 1 ? matches[0] : null;
    }
    return listEditor("authors", "add author", data.published ? null : function () { return { name: "" }; },
      function (row, path, author) {
        var mine = author === state.me;
        var name = input(path + ".name");
        name.readOnly = mine || data.published;
        row.appendChild(field(mine ? "You" : "Name", name));
      }, {
        reorder: !data.published,
        canRemove: function (author) {
          return data.published ? author === state.me && authors.length > 1 : author !== state.me;
        },
        removeLabel: data.published ? "remove myself" : "remove"
      });
  }

  function evidenceRows(key) {
    return listEditor(key, "add evidence", function () {
      return { type: key === "additional_evidence" ? "verification" : "formal_proof", title: "", url: null };
    }, function (row, p) {
      row.appendChild(field("Type", select(p + ".type", data.vocab.evidence)));
      row.appendChild(field("Title", input(p + ".title", { placeholder: "e.g. Lean formalization" })));
      var url = field("URL (optional)", input(p + ".url", { optional: true, type: "url", placeholder: "https://…" }));
      url.classList.add("wide");
      row.appendChild(url);
      var desc = field("Description (optional)", input(p + ".description", { optional: true, multiline: true, rows: 2 }));
      desc.classList.add("wide");
      row.appendChild(desc);
      // Only for repositories whose URL does not name the commit.
      var item = getPath(state.front, p) || {};
      var pin = h("details", { class: "pin wide" }, h("summary", { text: "Commit and archive ID" }),
        h("p", { class: "small muted", text: "For a repository, link to a specific commit, or give its hash here. A Software Heritage ID keeps it available if the repository goes away." }),
        h("div", { class: "row" },
          field("Commit hash", input(p + ".commit", { optional: true, spellcheck: false })),
          field("Software Heritage ID", input(p + ".swhid", { optional: true, placeholder: "swh:1:dir:…", spellcheck: false }))));
      pin.open = !!(item.commit || item.swhid);
      row.appendChild(pin);
    });
  }

  function section(name, legend) {
    var fs = h("fieldset", { "data-section": name, class: legend ? null : "single" });
    if (legend) fs.appendChild(h("legend", { text: legend }));
    for (var i = 2; i < arguments.length; i++) if (arguments[i]) fs.appendChild(arguments[i]);
    return fs;
  }

  function renderForm() {
    formRoot.innerHTML = "";
    var root = h("div", { class: "form-grid" });
    if (!state.front) {
      formRoot.appendChild(h("p", { class: "muted", text: "The frontmatter could not be read. Fix it in the Source tab." }));
      return;
    }
    if (!state.parseOk) {
      root.appendChild(h("div", { class: "stale", text: "There’s an error in the YAML at the top of your source. This form shows the last version we could read. Editing here will overwrite your latest source changes." }));
    }
    var f = state.front;

    root.appendChild(h("p", { class: "small muted" },
      "Text fields take Markdown with $…$ math. Cite as [@key], add figures as ![caption](figures/name.svg). ",
      h("a", { href: "/help", target: "_blank", rel: "noopener", text: "Format reference" })));
    root.appendChild(h("div", { class: "top-msgs" }));

    root.appendChild(section("title", null, field("Title", input("title"))));

    root.appendChild(section("authors", "Authors", authorRows()));

    var secondary = f.categories.secondary || (f.categories.secondary = []);
    var secBox = h("div", { "data-path": "categories.secondary" });
    secondary.forEach(function (c, i) {
      var row = h("div", { class: "row" });
      var sel = select("categories.secondary." + i, categoryOptions);
      sel.classList.add("grow");
      row.appendChild(sel);
      row.appendChild(h("button", { type: "button", class: "link small", text: "remove", onclick: function () { secondary.splice(i, 1); renderForm(); changed(); } }));
      secBox.appendChild(row);
    });
    if (secondary.length < 4) {
      secBox.appendChild(h("button", { type: "button", class: "add", text: "+ add cross-list", onclick: function () {
        secondary.push(f.categories.primary === "cs.CC" ? "cs.DS" : "cs.CC"); renderForm(); changed();
      } }));
    }
    root.appendChild(section("categories", "Categories and keywords",
      field("Primary category", select("categories.primary", categoryOptions)),
      field("Cross-lists", secBox),
      field("Keywords", input("keywords", { list: true, suggest: "keywords", placeholder: "comma-separated" })),
      field("MSC2020 codes (optional)", input("msc", { list: true, suggest: "msc", placeholder: "e.g. 05C15, 68Q17", spellcheck: false }))));

    // The length only matters near the limit.
    var counter = h("div", { class: "counter" });
    function updateCounter(v) {
      var n = effLen(v || ""), max = data.limits.abstract_chars;
      counter.textContent = n > 0.8 * max ? n + " / " + max : "";
      counter.classList.toggle("over", n > max);
    }
    updateCounter(f.abstract);
    root.appendChild(section("abstract", null,
      field("Abstract", input("abstract", { multiline: true, rows: 6, cls: "md", oninput: updateCounter })), counter));

    root.appendChild(section("body", null,
      h("p", { class: "small muted", text: "Give the background and state the result and its assumptions precisely. A brief proof sketch is welcome. Keep the full paper separate." }),
      field("Announcement text", input("body", { multiline: true, rows: 18, cls: "md body", spellcheck: true }))));

    root.appendChild(section("evidence", "Supporting evidence",
      h("p", { class: "small muted", text: "Include at least one item. Link to a proof, code, data or notes, or describe how you checked the result." }),
      evidenceRows("evidence")));

    var ai = f.ai_disclosure || (f.ai_disclosure = { status: "unspecified" });
    root.appendChild(section("ai_disclosure", "AI use",
      field("Status", select("ai_disclosure.status", data.vocab.ai, function () { renderForm(); })),
      ai.status === "disclosed" ? field("How AI was used", input("ai_disclosure.description", { optional: true, multiline: true, rows: 2 })) : null));

    var collab = f.collaboration || (f.collaboration = { status: "closed" });
    root.appendChild(section("manuscript", "Manuscript and collaboration",
      h("p", { class: "small muted" },
        "Announce results you plan to write up in a paper. If you haven’t begun writing, choose “Not started”. ",
        h("a", { href: "/rules#manuscript", target: "_blank", rel: "noopener", text: "Manuscript guidelines" })),
      field("Manuscript", select("manuscript.status", data.vocab.manuscript)),
      field("Collaboration", select("collaboration.status", data.vocab.collaboration, function () { renderForm(); })),
      collab.status !== "closed" ? field("What kind of collaboration, and how to reach you", input("collaboration.description", { optional: true, multiline: true, rows: 3 })) : null));

    // Rarely needed at submission: behind "More".
    var macros = f.macros || (f.macros = {});
    var related = f.related_publications || [];
    var additional = f.additional_evidence || [];
    var counts = [];
    if (related.length) counts.push(related.length + " related publication" + (related.length === 1 ? "" : "s"));
    if (additional.length) counts.push(additional.length + " later evidence");
    if (Object.keys(macros).length) counts.push(Object.keys(macros).length + " macro" + (Object.keys(macros).length === 1 ? "" : "s"));
    var more = h("details", { class: "more", open: state.moreOpen || null },
      h("summary", { text: "Related publications, math macros" + (counts.length ? " (" + counts.join(", ") + ")" : "") }));
    more.addEventListener("toggle", function () { state.moreOpen = more.open; });

    more.appendChild(section("related_publications", "Related publications",
      listEditor("related_publications", "add publication", function () { return { type: "arxiv", citation: "" }; }, function (row, p) {
        row.appendChild(field("Type", select(p + ".type", data.vocab.related)));
        row.appendChild(field("Identifier", input(p + ".identifier", { optional: true, placeholder: "arXiv:…, doi:…" })));
        var c = field("Citation", input(p + ".citation")); c.classList.add("wide"); row.appendChild(c);
        var u = field("URL", input(p + ".url", { optional: true, type: "url" })); u.classList.add("wide"); row.appendChild(u);
      })));

    if (data.is_revision || additional.length) {
      more.appendChild(section("additional_evidence", "Evidence added later", evidenceRows("additional_evidence")));
    }

    var macroBox = h("div", { "data-path": "macros" });
    Object.keys(macros).forEach(function (name) {
      var nameIn = h("input", { type: "text", value: name, spellcheck: "false" });
      var defIn = h("input", { type: "text", value: macros[name], spellcheck: "false" });
      function rebuild() {
        // Rebuild the ordered map from the rows.
        var out = {};
        macroBox.querySelectorAll(".listrow").forEach(function (r) {
          var ins = r.querySelectorAll("input");
          if (ins[0].value.trim()) out[ins[0].value.trim()] = ins[1].value;
        });
        f.macros = out;
        touch("macros");
        changed();
      }
      nameIn.addEventListener("input", rebuild);
      defIn.addEventListener("input", rebuild);
      macroBox.appendChild(h("div", { class: "listrow macro-row" },
        field("Macro", nameIn), field("Definition (#1, #2 for arguments)", defIn),
        h("div", { class: "msgs" }),
        h("span", { class: "remove" }, h("button", { type: "button", class: "link", text: "remove", onclick: function () {
          delete macros[name]; renderForm(); changed();
        } }))));
    });
    macroBox.appendChild(h("button", { type: "button", class: "add", text: "+ add macro", onclick: function () {
      var n = "\\new", k = 1;
      while (macros[n]) n = "\\new" + (++k);
      macros[n] = ""; renderForm(); changed();
    } }));
    more.appendChild(section("macros", "Math macros", macroBox));
    root.appendChild(more);

    formRoot.appendChild(root);
    annotateForm();
  }

  // ---------------------------------------------------------------- figures

  function renderFigures() {
    var list = $("fig-list");
    list.innerHTML = "";
    $("fig-count").textContent = "(" + state.figures.length + ")";
    var grid = h("div", { class: "figlist" });
    state.figures.forEach(function (fig) {
      var snippet = "![Caption](figures/" + fig.name + ")";
      grid.appendChild(h("div", { class: "fig" },
        h("img", { src: fig.url, alt: fig.name, loading: "lazy" }),
        h("code", { text: "figures/" + fig.name }),
        h("div", { class: "muted", text: Math.round(fig.size / 1024) + " KiB" + (fig.width ? " · " + fig.width + "×" + fig.height : "") }),
        h("div", null,
          h("button", { type: "button", class: "link", text: "copy Markdown", title: "Copy " + snippet + " to paste into the text",
            onclick: function (ev) { copySnippet(snippet, ev.currentTarget); } }),
          " · ",
          h("button", { type: "button", class: "link", text: "delete", onclick: function () { deleteFigure(fig.name); } }))));
    });
    list.appendChild(grid);
  }

  // Copies the figure's Markdown for the author to paste where it belongs.
  // The clipboard API needs a secure context (not plain http on a LAN
  // address), so fall back to the older copy command.
  function copySnippet(snippet, btn) {
    var label = btn.textContent;
    function done(ok) {
      btn.textContent = ok ? "copied" : "copy failed";
      setTimeout(function () { btn.textContent = label; }, 1500);
    }
    function fallback() {
      var ta = h("textarea", { readonly: "" });
      ta.value = snippet;
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      document.body.appendChild(ta);
      ta.select();
      var ok = false;
      try { ok = document.execCommand("copy"); } catch (e) { ok = false; }
      document.body.removeChild(ta);
      btn.focus();
      done(ok);
    }
    if (navigator.clipboard && window.isSecureContext) {
      navigator.clipboard.writeText(snippet).then(function () { done(true); }, fallback);
    } else {
      fallback();
    }
  }

  function figureRequest(url, opts) {
    opts.headers = Object.assign({ "X-CSRF-Token": csrf() }, opts.headers || {});
    opts.credentials = "same-origin";
    return fetch(url, opts).then(function (r) {
      return r.json().then(function (d) {
        if (!r.ok) throw new Error(d.error || ("HTTP " + r.status));
        return d;
      });
    }).then(function (d) {
      state.figures = d.figures;
      renderFigures();
      if (d.errors && d.errors.length) alert(d.errors.join("\n"));
      // Re-render the preview with the new figure set.
      schedule(state.lastEdited, 0);
    }).catch(function (e) { alert("Figure upload failed: " + e.message); });
  }

  $("fig-upload").addEventListener("change", function (ev) {
    var files = ev.target.files;
    if (!files.length) return;
    var fd = new FormData();
    for (var i = 0; i < files.length; i++) {
      if (files[i].size > data.limits.figure_bytes * 4) { alert(files[i].name + " is too large."); continue; }
      fd.append("file", files[i], files[i].name);
    }
    ev.target.value = "";
    figureRequest("/api/drafts/" + data.draft_id + "/figures", { method: "POST", body: fd });
  });

  function deleteFigure(name) {
    if (!confirm("Delete figure " + name + "?")) return;
    figureRequest("/api/drafts/" + data.draft_id + "/figures/delete", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ name: name })
    });
  }

  // ------------------------------------------------------------------ start

  renderFigures();
  var initial = (location.hash || "").slice(1);
  showTab(["form", "source", "bib", "figures", "preview"].indexOf(initial) >= 0 ? initial : "form");
  state.lastEdited = "source";
  sync();
})();
