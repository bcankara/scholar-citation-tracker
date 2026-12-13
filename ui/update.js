"use strict";
// The small update window. The backend opens it when a background check finds a version the user
// has not postponed; the main window is not needed for it. "Later" (and closing the window)
// postpones the version for 24 hours; "Install now" downloads and installs it.
(function () {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const t = (k, p) => window.I18N.t(k, p);
  const $ = (s) => document.querySelector(s);
  let installing = false;
  let hasNotes = false;
  let nf = new Intl.NumberFormat("en-US");

  /** Release notes are written in Turkish and English under "## Türkçe" and "## English": keep the UI language's part. */
  function langSection(text) {
    const parts = text.split(/^##\s+(Türkçe|English)\s*$/m);
    if (parts.length < 3) return text;
    const want = window.I18N.lang === "tr" ? "Türkçe" : "English";
    for (let i = 1; i < parts.length; i += 2) if (parts[i] === want) return parts[i + 1];
    return text;
  }

  /** Release notes in a short, plain form: no markdown heading marks or bold, at most 600 characters. */
  function notesExcerpt(notes) {
    const plain = langSection(String(notes || "").replace(/\r/g, "")).replace(/^#{1,6}\s*/gm, "").replace(/\*\*/g, "").trim();
    if (plain.length <= 600) return plain;
    const cut = plain.slice(0, 600), i = cut.lastIndexOf("\n");
    return (i > 300 ? cut.slice(0, i) : cut).trimEnd() + "…";
  }

  function showProgress(text, pct) {
    $("#updProgress").hidden = false;
    $("#updProgressText").textContent = text;
    if (pct !== null && pct !== undefined) $("#updBarFill").style.width = pct + "%";
  }

  // the notes make room for the progress bar and the error text
  function showNotes(on) { $("#updNotesWrap").hidden = !(on && hasNotes); }

  function setBusy(on) {
    installing = on;
    if (on) showNotes(false);
    $("#updLater").disabled = on;
    $("#updInstall").disabled = on;
  }

  function showError(text) {
    setBusy(false);
    showNotes(false);
    $("#updProgress").hidden = true;
    $("#updError").hidden = false;
    $("#updError").textContent = text;
    $("#updLater").hidden = true;
    $("#updInstall").hidden = true;
    $("#updClose").hidden = false;
    $("#updClose").focus();
  }

  async function later() {
    if (installing) return;
    try { await invoke("update_later"); } catch (e) { /* an install started elsewhere: stay open */ }
  }

  async function install() {
    if (installing) return;
    setBusy(true);
    $("#updError").hidden = true;
    showProgress(t("update.downloading", { percent: "0%" }), 0);
    try {
      await invoke("install_update");
      // On Windows the installer ends this process; on macOS the bundle is replaced in place.
      showProgress(t("upd.starting"), 100);
      await window.__TAURI__.process.relaunch();
    } catch (e) {
      const msg = String(e);
      if (/already in progress/.test(msg)) {
        // started from the main window: this window only follows the progress
        setBusy(true);
        showProgress(t("update.in_progress"), null);
        return;
      }
      showError(t("update.failed", { error: msg }));
    }
  }

  async function init() {
    const safe = async (f, d) => { try { return await f(); } catch (e) { return d; } };
    const platform = await safe(() => invoke("platform"), "windows");
    window.I18N.setPlatform(platform);
    const settings = await safe(() => invoke("get_settings"), null);
    if (settings && settings.theme) window.SCTTheme.set(settings.theme);
    window.I18N.setLang(settings && settings.language ? settings.language : navigator.language);
    nf = new Intl.NumberFormat(window.I18N.locale);

    const info = await safe(() => invoke("get_pending_update"), null);
    const current = info ? info.current : await safe(() => invoke("app_version"), "");
    if (info) {
      $("#updTitle").textContent = t("upd.title", { version: info.version });
      const notes = notesExcerpt(info.notes);
      $("#updNotes").textContent = notes;
      hasNotes = !!notes;
      showNotes(true);
    } else {
      $("#updTitle").textContent = t("upd.none");
      $("#updInstall").disabled = true;
    }
    $("#updCurrent").textContent = t("upd.current", { version: current });

    $("#updLater").addEventListener("click", later);
    $("#updInstall").addEventListener("click", install);
    $("#updClose").addEventListener("click", () => invoke("update_later").catch(() => {}));
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && !installing) { e.preventDefault(); if ($("#updClose").hidden) later(); else $("#updClose").click(); }
    });

    await listen("update-progress", (e) => {
      const p = e.payload;
      setBusy(true);
      $("#updError").hidden = true;
      if (p.done) { showProgress(t("upd.starting"), 100); return; }
      const pct = p.total ? Math.min(100, Math.round((p.downloaded / p.total) * 100)) : null;
      showProgress(t("update.downloading", { percent: pct === null ? nf.format(Math.round(p.downloaded / 1024)) + " KB" : pct + "%" }), pct);
    });
    if (info) $("#updInstall").focus();
  }

  init();
})();
