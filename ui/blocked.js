"use strict";
// The small window that opens when Google Scholar refuses the profile page (CAPTCHA). It explains
// what the user can do; "Try again" starts the usual manual check and follows it by the status events.
(function () {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const t = (k, p) => window.I18N.t(k, p);
  const $ = (s) => document.querySelector(s);
  let asked = false;    // "Try again" was pressed
  let running = false;  // a check is running; its result is the next state that is not "running"

  const safe = async (f, d) => { try { return await f(); } catch (e) { return d; } };
  const close = () => invoke("close_block_window").catch((e) => console.error(e));

  function showState(text, cls) {
    const el = $("#blkState");
    el.textContent = text;
    el.className = "blk-state caption" + (cls ? " " + cls : "");
    el.hidden = false;
  }

  function trying() {
    // aria-disabled, not disabled: the focus stays on the button while the check runs
    $("#blkRetry").setAttribute("aria-disabled", "true");
    showState(t("blk.trying"));
  }

  function result(st) {
    $("#blkRetry").removeAttribute("aria-disabled");
    if (!st.last_error) {
      showState(t("blk.done"), "ok");
      $("#blkTitle").textContent = t("blk.done_title");
      $("#blkAdvice").hidden = true;
      $("#blkDetails").hidden = true;
      $("#blkRetry").hidden = true;
      $("#blkClose").hidden = true;
      $("#blkOk").hidden = false;
      $("#blkOk").focus();
      return;
    }
    $("#blkTitle").textContent = t("blk.title"); // blocked again after it had got through
    $("#blkAdvice").hidden = false;
    $("#blkDetails").hidden = !$("#blkDetail").textContent;
    $("#blkRetry").hidden = false;
    $("#blkClose").hidden = false;
    $("#blkOk").hidden = true;
    const kind = st.last_error_kind;
    showState(kind === "blocked" ? t("blk.still") : kind === "network" ? t("blk.network") : t("blk.failed", { error: st.last_error }), "bad");
  }

  function onStatus(st) {
    if (st.state === "running") {
      running = true;
      if (asked) trying();
      return;
    }
    if (!running) return;
    running = false;
    // a check the program started on its own only changes the window when it gets through
    if (asked || !st.last_error) result(st);
  }

  async function retry() {
    if ($("#blkRetry").getAttribute("aria-disabled") === "true") return;
    asked = true;
    trying();
    try {
      if (await invoke("refresh_now")) return;
      // not started: either a check is running already (its events will follow), or there is no profile
      const st = await invoke("get_status");
      if (st.state === "running") running = true;
      else result(st);
    } catch (e) {
      result({ last_error: String(e) });
    }
  }

  async function init() {
    window.I18N.setPlatform(await safe(() => invoke("platform"), "windows"));
    const settings = await safe(() => invoke("get_settings"), null);
    if (settings && settings.theme) window.SCTTheme.set(settings.theme);
    window.I18N.setLang(settings && settings.language ? settings.language : navigator.language);

    $("#blkRetry").addEventListener("click", retry);
    $("#blkClose").addEventListener("click", close);
    $("#blkOk").addEventListener("click", close);
    document.addEventListener("keydown", (e) => { if (e.key === "Escape") { e.preventDefault(); close(); } });
    $("#blkRetry").focus();

    await listen("status", (e) => onStatus(e.payload));
    const st = await safe(() => invoke("get_status"), null);
    if (st && st.state === "running") running = true;

    const info = await safe(() => invoke("get_block_info"), null);
    if (!info) return;
    $("#blkHasData").hidden = !info.has_data;
    $("#blkDetail").textContent = info.detail || "";
    $("#blkDetails").hidden = !info.detail;
  }

  init();
})();
