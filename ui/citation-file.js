"use strict";
// The citation file ("Atıf dosyası"): the second view of the Report page. One row per (own article,
// citing work), with the index and the evidence mark entered by the user. Loading this file touches
// nothing; app.js calls init(), and report.js only uses the reference helpers for the PDF.
(function () {
  const INDEXES = ["sci", "esci", "scopus", "trdizin", "other_int", "book_int", "book_nat", "none"];
  const TYPES = ["article", "review", "book", "book-chapter", "editorial", "letter", "software-paper", "unknown",
    "preprint", "repository", "dissertation", "conference-paper", "dataset", "other"];
  const t = (k, p) => window.I18N.t(k, p);
  const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  const num = (n) => new Intl.NumberFormat(window.I18N.locale).format(n);
  const $ = (s, r = document) => r.querySelector(s);

  // ------------------------------------------------------------ reference helpers (also used by the PDF)
  const yearOf = (r) => r.year_override ?? r.work.year;
  const idxName = (idx) => t("cf.idx_" + (idx || "empty"));
  const typeName = (type) => t("cf.type_" + (TYPES.includes(type) ? type : "other"));
  /** "Example Letters 12(3), 101–118"; only what is known. */
  function venueText(w) {
    const vol = (w.volume || "") + (w.issue ? `(${w.issue})` : "");
    const pages = w.first_page ? w.first_page + (w.last_page && w.last_page !== w.first_page ? "–" + w.last_page : "") : "";
    return [[w.venue, vol].filter(Boolean).join(" "), pages].filter(Boolean).join(", ");
  }
  function reasonText(r) {
    if (r.reason === "forced_out") return t("cf.why_forced");
    if (r.reason === "type") return t("cf.why_type", { type: typeName(r.work.type) });
    if (r.reason === "self") return t("cf.why_self_" + (r.self_by || "name"));
    return "";
  }

  // ------------------------------------------------------------ state
  let ctx = null;
  const st = { year: null, article: "", query: "", part: "", types: null, data: null, error: "", seq: 0, open: new Set(), loading: false };
  const keyOf = (r) => r.article.key + "\u0001" + r.work.id;
  let rows = new Map(); // key -> row of the shown data
  const noteTimers = new Map();
  let saving = Promise.resolve(); // the edits on their way to the database
  let shownSig = "";

  const thisYear = () => new Date().getFullYear();
  const filter = () => {
    const y = st.year === "all" ? null : Number(st.year);
    return { year_from: y, year_to: y, articles: st.article ? [st.article] : [], types: st.types };
  };
  const visible = () => !!ctx && ctx.isShown();
  const errText = (e) => (e && e.message) || String(e);

  // ------------------------------------------------------------ loading
  async function load() {
    if (!ctx) return;
    if (st.year === null) st.year = String(thisYear());
    const seq = ++st.seq;
    let data = null, error = "";
    try { data = await ctx.invoke("get_citation_file", { filter: filter() }); } catch (e) { error = errText(e); }
    if (seq !== st.seq) return;
    st.data = data || st.data;
    st.error = error;
    if (visible()) render();
  }

  /** Draws what changed: the same rows in the same places are patched, so nothing loses focus. */
  function render() {
    const d = st.data;
    const bar = $("#cfInfo");
    if (st.error) info(st.error, true);
    else if (bar.dataset.load) info("");
    bar.dataset.load = st.error ? "1" : "";
    if (!d) return;
    renderControls();
    renderSummary();
    const pending = $("#cfPending");
    pending.hidden = !(d.pending_reread > 0);
    pending.textContent = t("cf.pending");
    rows = new Map(d.rows.map((r) => [keyOf(r), r]));
    const sig = signature();
    if (sig === shownSig) patchRows(); else renderList();
    shownSig = sig;
  }

  /** What decides which rows are drawn and where. */
  function signature() {
    const d = st.data;
    return JSON.stringify([window.I18N.lang, st.part, st.query, [...st.open], st.year, st.article, !!ctx.historyOn(),
      d.rows.map((r) => [keyOf(r), r.include_state, r.reason, r.self_by, r.is_self, r.year_override, r.include, r.self_override])]);
  }

  function info(text, err) {
    const bar = $("#cfInfo");
    bar.textContent = text;
    bar.className = "infobar" + (err ? " err" : "");
    bar.hidden = !text;
  }

  function renderControls() {
    const d = st.data;
    const years = new Set([thisYear(), ...d.years_available]);
    if (st.year !== "all") years.add(Number(st.year));
    const ys = $("#cfYear");
    ys.innerHTML = [...years].sort((a, b) => b - a).map((y) => `<option value="${y}">${y}</option>`).join("") + `<option value="all">${esc(t("cf.all_years"))}</option>`;
    ys.value = st.year;
    const as = $("#cfArticle");
    const arts = d.articles.slice().sort((a, b) => a.title.localeCompare(b.title, window.I18N.locale));
    as.innerHTML = `<option value="">${esc(t("cw.all_articles"))}</option>` + arts.map((a) => `<option value="${esc(a.key)}">${esc(a.title.length > 70 ? a.title.slice(0, 69) + "…" : a.title)}</option>`).join("");
    as.value = st.article;
    const on = d.types.filter((x) => x.on).length;
    $("#cfTypesText").textContent = t("cf.types_btn", { on, total: d.types.length });
    if (!$("#cfTypesMenu").hidden) {
      for (const x of d.types) {
        const n = $(`#cfTypesMenu [data-n="${x.key}"]`);
        if (n) n.textContent = num(x.count);
      }
    }
  }

  /** The summary parts are filters. */
  function summaryParts() {
    const s = st.data.summary;
    return [["in", "cf.sum_in", s.in], ["self", "cf.sum_self", s.out_self], ["type", "cf.sum_type", s.out_type],
      ["forced", "cf.sum_forced", s.out_forced], ["noindex", "cf.sum_noindex", s.venues_without_index]].filter(([id, , n]) => n > 0 || id === "in" || id === st.part);
  }
  function renderSummary() {
    const box = $("#cfSummary");
    const had = box.contains(document.activeElement) ? document.activeElement.dataset.part : null;
    box.innerHTML = summaryParts().map(([id, key, n]) =>
      `<button type="button" class="cf-sum" data-part="${id}" aria-pressed="${st.part === id}">${esc(t(key, { n: num(n) }))}</button>`).join('<span class="cf-sep">·</span>')
      + (st.part ? `<button type="button" class="btn btn-link" data-part="">${esc(t("cf.clear_filter"))}</button>` : "");
    if (had !== null) (box.querySelector(`[data-part="${had}"]`) || box.querySelector("button"))?.focus();
  }

  const matchesPart = (r) => {
    if (st.part === "in") return r.include_state === "in";
    if (st.part === "self") return r.reason === "self";
    if (st.part === "type") return r.reason === "type";
    if (st.part === "forced") return r.reason === "forced_out";
    if (st.part === "noindex") return r.include_state === "in" && !r.idx && !!r.work.venue_id;
    return true;
  };
  const matchesQuery = (r) => {
    const loc = window.I18N.locale;
    const q = st.query.trim().toLocaleLowerCase(loc);
    return !q || `${r.work.title} ${r.work.authors.join(" ")} ${r.work.venue} ${r.work.doi} ${r.note} ${r.article.title}`.toLocaleLowerCase(loc).includes(q);
  };

  // ------------------------------------------------------------ the list
  const link = (url, text, cls) => `<a href="#" class="${cls}" data-url="${esc(url)}">${esc(text)}</a>`;
  // a "#" or "?" inside a DOI would cut the address there
  const doiUrl = (doi) => "https://doi.org/" + encodeURI(doi).replace(/[?#]/g, encodeURIComponent);

  function authorsText(list) {
    if (list.length <= 8) return list.join(", ");
    return list.slice(0, 6).join(", ") + " " + t("cf.more_authors", { n: num(list.length - 6) });
  }

  function refHtml(r) {
    const w = r.work;
    const tags = [];
    if (r.is_coauthor) tags.push(t("cf.coauthor"));
    if (r.is_self && r.include_state === "in") tags.push(t("cf.self"));
    if (w.manual) tags.push(t("cf.manual"));
    for (const k of r.warnings) if (k === "no_volume_issue" || k === "not_reread" || k === "no_year") tags.push(t("cf.warn_" + k));
    const url = w.doi ? doiUrl(w.doi) : w.url;
    const title = url ? link(url, w.title || "–", "title-link") : `<span class="body-strong">${esc(w.title || "–")}</span>`;
    return `${w.authors.length ? `<span title="${esc(w.authors.join(", "))}">${esc(authorsText(w.authors))}</span>. ` : ""}${title}. <span class="cf-src">${esc(venueText(w))}</span>`
      + ` <span class="cf-doi">${w.doi ? link(doiUrl(w.doi), "doi:" + w.doi, "cf-doilink") : esc(t("cf.no_doi"))}</span>`
      + (tags.length ? `<div class="cf-tags">${tags.map(esc).join(" · ")}</div>` : "");
  }

  function rowHtml(r) {
    const k = keyOf(r), w = r.work, name = w.title || "–";
    const year = yearOf(r);
    const yearBtn = `<button type="button" class="cf-year${r.year_override != null ? " changed" : ""}" data-act="year" title="${esc(t("cf.year_change"))}" aria-label="${esc(t("cf.year_aria", { year: year ?? t("cf.no_year"), title: name }))}">${year ?? "–"}</button>`;
    const menu = `<button type="button" class="btn btn-icon cf-menu-btn" data-act="menu" aria-haspopup="menu" aria-label="${esc(t("cf.menu", { title: name }))}" title="${esc(t("cf.menu_tip"))}"><span class="icon">&#xE712;</span></button>`;
    if (r.include_state !== "in") {
      return `<div class="cf-row cf-out" data-k="${esc(k)}"><span class="cf-no"></span><div class="cf-ref">${refHtml(r)}</div>${yearBtn}
        <div class="cf-why"><span>${esc(reasonText(r))}</span><button type="button" class="btn" data-act="putin">${esc(t("cf.put_in"))}</button></div>${menu}</div>`;
    }
    const opts = ["", ...INDEXES].map((v) => `<option value="${v}"${v === (r.idx || "") ? " selected" : ""}>${esc(idxName(v))}</option>`).join("");
    return `<div class="cf-row" data-k="${esc(k)}"><span class="cf-no">${r.n ?? ""}</span><div class="cf-ref">${refHtml(r)}</div>${yearBtn}
      <select class="input select cf-idx" data-act="idx" aria-label="${esc(t("cf.idx_aria", { venue: w.venue || name }))}"${w.venue_id ? "" : ` disabled title="${esc(t("cf.no_venue"))}"`}>${opts}</select>
      <label class="check cf-ev" data-label="${esc(t("cf.ev_ready"))}" title="${esc(t("cf.ev_ready"))}"><input type="checkbox" data-act="ev"${r.evidence ? " checked" : ""} aria-label="${esc(t("cf.ev_aria", { title: name }))}"><span class="check-box"></span></label>
      <textarea class="input cf-note" data-act="note" rows="1" spellcheck="false" maxlength="1000" placeholder="${esc(t("cf.note"))}" aria-label="${esc(t("cf.note_aria", { title: name }))}">${esc(r.note)}</textarea>${menu}</div>`;
  }

  function patchRows() {
    for (const el of $("#cfList").querySelectorAll(".cf-row")) {
      const r = rows.get(el.dataset.k);
      if (!r || r.include_state !== "in") continue;
      const no = $(".cf-no", el); if (no.textContent !== String(r.n ?? "")) no.textContent = r.n ?? "";
      const sel = $(".cf-idx", el); if (sel.value !== (r.idx || "")) sel.value = r.idx || "";
      $('input[data-act="ev"]', el).checked = r.evidence;
      const note = $(".cf-note", el); if (note !== document.activeElement && !noteTimers.has(el.dataset.k)) note.value = r.note;
    }
  }

  function emptyState(text, button, act) {
    return `<div class="cf-empty"><p class="secondary">${esc(text)}</p>${button ? `<button type="button" class="btn btn-primary" data-act="${act}">${esc(button)}</button>` : ""}</div>`;
  }

  function renderList() {
    const d = st.data;
    const box = $("#cfList");
    const sc = $(".content");
    const top = sc.scrollTop;
    const f = document.activeElement, row = f && box.contains(f) ? f.closest(".cf-row") : null;
    const focusAt = row ? { k: row.dataset.k, act: f.dataset.act, i: [...box.querySelectorAll(".cf-row")].indexOf(row) } : null;
    const groups = new Map();
    for (const r of d.rows) {
      if (!matchesPart(r) || !matchesQuery(r)) continue;
      let g = groups.get(r.article.key);
      if (!g) groups.set(r.article.key, (g = { article: r.article, inRows: [], outRows: [] }));
      (r.include_state === "in" ? g.inRows : g.outRows).push(r);
    }
    // with a filter or a search, what matches is shown at once
    const openAll = !!st.query.trim() || ["self", "type", "forced"].includes(st.part);
    let html = "";
    if (!d.rows.length) {
      if (!d.years_available.length) {
        html = ctx.historyOn() ? emptyState(t("cf.empty_none")) : emptyState(t("cf.empty_history"), t("cf.empty_history_btn"), "history");
      } else if (st.year !== "all" && !d.years_available.includes(Number(st.year))) {
        const latest = Math.max(...d.years_available);
        html = emptyState(t("cf.empty_year", { year: st.year }), t("cf.empty_year_btn", { year: latest }), "latest");
      } else html = emptyState(t("cf.empty_none"));
    } else if (!groups.size) html = emptyState(t("cf.empty_filter"), t("cf.clear_filter"), "clear");
    else {
      html = `<div class="cf-head" aria-hidden="true"><span class="cf-no">${esc(t("cf.col_no"))}</span><span class="cf-ref">${esc(t("cf.col_ref"))}</span><span class="cf-year">${esc(t("cf.col_year"))}</span>
        <span class="cf-idx" title="${esc(t("cf.idx_hint"))}">${esc(t("cf.col_idx"))}</span><span class="cf-ev" title="${esc(t("cf.ev_ready"))}" aria-label="${esc(t("cf.ev_ready"))}">${esc(t("cf.col_ev"))}</span><span class="cf-note">${esc(t("cf.note"))}</span><span class="cf-menu-btn"></span></div>`;
      const per = new Map(d.per_article.map((a) => [a.key, a]));
      for (const [key, g] of groups) {
        const a = g.article;
        const open = openAll || st.open.has(key);
        html += `<section class="cf-group"><h3 class="cf-title"><span>${esc(a.title)}</span><span class="caption secondary">${esc([a.year, a.venue].filter(Boolean).join(" · "))}${a.year || a.venue ? " · " : ""}${esc(t("cf.group_count", { n: num(per.get(key)?.in ?? g.inRows.length) }))}</span></h3>`
          + g.inRows.map(rowHtml).join("");
        if (g.outRows.length) {
          html += `<button type="button" class="cf-outbtn" data-act="outs" data-key="${esc(key)}" aria-expanded="${open}"${openAll ? " disabled" : ""}><span class="icon">${open ? "&#xE70D;" : "&#xE76C;"}</span><span>${esc(t("cf.outs", { n: num(g.outRows.length) }))}</span></button>`
            + (open ? g.outRows.map(rowHtml).join("") : "");
        }
        html += "</section>";
      }
    }
    box.innerHTML = html;
    sc.scrollTop = top;
    if (focusAt) {
      const all = [...box.querySelectorAll(".cf-row")];
      // the row itself, or the one that moved into its place
      const el = all.find((x) => x.dataset.k === focusAt.k) || all[Math.min(focusAt.i, all.length - 1)];
      const target = el && (el.querySelector(`[data-act="${focusAt.act}"]`) || el.querySelector('[data-act="menu"]'));
      target?.focus({ preventScroll: false });
    }
  }

  /** A change of the view (filter, search, open group): draw again. */
  function redraw() { if (!st.data) return; renderSummary(); shownSig = signature(); renderList(); }

  // ------------------------------------------------------------ edits
  async function save(command, args, { reload = true } = {}) {
    const sent = ctx.invoke(command, args);
    saving = Promise.allSettled([saving, sent]);
    try { await sent; }
    catch (e) { ctx.toast(errText(e), true); shownSig = ""; reload = true; }
    if (reload) await load();
  }
  const mark = (r, patch, opts) => save("set_citation_mark", { article_key: r.article.key, citing_id: r.work.id, patch }, opts);

  function setIndex(r, idx) {
    for (const x of st.data.rows) if (x.work.venue_id === r.work.venue_id) x.idx = idx;
    patchRows(); // the other rows of this journal change at once
    save("set_venue_index", { venue_id: r.work.venue_id, venue_name: r.work.venue, idx });
  }

  function noteLater(k, value) {
    clearTimeout(noteTimers.get(k)?.timer);
    const entry = { value, timer: setTimeout(() => flushNote(k), 700) };
    noteTimers.set(k, entry);
  }
  function flushNote(k) {
    const e = noteTimers.get(k), r = rows.get(k);
    if (!e) return;
    clearTimeout(e.timer);
    noteTimers.delete(k);
    if (!r || r.note === e.value) return;
    r.note = e.value;
    mark(r, { note: e.value }, { reload: false });
  }

  // ------------------------------------------------------------ menus
  let menuOpener = null;
  function closeMenu(focus) {
    const m = $("#cfMenu");
    if (m.hidden) return;
    m.hidden = true;
    menuOpener?.setAttribute("aria-expanded", "false");
    if (focus) menuOpener?.focus();
  }
  function openMenu(btn, r) {
    const items = [];
    items.push(r.include_state === "in" ? ["out", t("cf.leave_out")] : ["putin", t("cf.put_in")]);
    items.push(r.is_self ? ["notself", t("cf.not_self")] : ["self", t("cf.is_self")]);
    if (r.include != null || r.self_override != null) items.push(["rule", t("cf.by_rule")]);
    items.push(["year", t("cf.year_change")]);
    if (r.work.manual) items.push(["remove", t("cf.remove_manual")]);
    const m = $("#cfMenu");
    m.innerHTML = items.map(([id, label]) => `<button type="button" role="menuitem" data-m="${id}">${esc(label)}</button>`).join("");
    m.dataset.k = keyOf(r);
    m.hidden = false;
    menuOpener = btn;
    btn.setAttribute("aria-expanded", "true");
    const b = btn.getBoundingClientRect();
    m.style.left = Math.max(8, b.right - m.offsetWidth) + "px";
    m.style.top = (b.bottom + m.offsetHeight + 8 > innerHeight ? b.top - m.offsetHeight - 4 : b.bottom + 4) + "px";
    m.firstElementChild.focus();
  }
  function menuAct(id) {
    const r = rows.get($("#cfMenu").dataset.k);
    closeMenu(true);
    if (!r) return;
    if (id === "out") mark(r, { include: 0 });
    else if (id === "putin") mark(r, { include: 1 });
    else if (id === "self") mark(r, { self_override: 1 });
    else if (id === "notself") mark(r, { self_override: 0 });
    else if (id === "rule") mark(r, { include: null, self_override: null });
    else if (id === "year") openYear(r);
    else if (id === "remove") save("remove_manual_citation", { article_key: r.article.key, citing_id: r.work.id });
  }

  function closeTypes(focus) {
    const m = $("#cfTypesMenu");
    if (m.hidden) return;
    m.hidden = true;
    $("#cfTypesBtn").setAttribute("aria-expanded", "false");
    if (focus) $("#cfTypesBtn").focus();
  }
  function toggleTypes() {
    const m = $("#cfTypesMenu");
    if (!m.hidden) { closeTypes(false); return; }
    if (!st.data) return;
    m.innerHTML = st.data.types.map((x) => `<label class="check"><input type="checkbox" value="${esc(x.key)}"${x.on ? " checked" : ""}><span class="check-box"></span><span>${esc(typeName(x.key))}</span><span class="cf-n" data-n="${esc(x.key)}">${num(x.count)}</span></label>`).join("");
    m.hidden = false;
    $("#cfTypesBtn").setAttribute("aria-expanded", "true");
    m.querySelector("input")?.focus();
  }

  // ------------------------------------------------------------ dialogs
  let yearRow = null, yearOpener = null, doiOpener = null, adding = false;

  function openYear(r) {
    yearRow = r;
    yearOpener = document.activeElement;
    $("#cfYearWork").textContent = r.work.title;
    $("#cfYearInput").value = yearOf(r) ?? "";
    $("#cfYearHint").textContent = t("cf.year_hint", { year: r.work.year ?? t("cf.no_year") });
    $("#cfYearError").hidden = true;
    $("#cfYearReset").hidden = r.year_override == null;
    $("#cfYearDialog").hidden = false;
    $("#cfYearInput").select();
  }
  function closeYear() {
    if ($("#cfYearDialog").hidden) return;
    $("#cfYearDialog").hidden = true;
    ctx.focusBack(yearOpener);
  }
  function saveYear(value) {
    const r = yearRow;
    closeYear();
    if (r) mark(r, { year_override: value === r.work.year ? null : value });
  }

  async function openDoi() {
    doiOpener = document.activeElement;
    const arts = await ctx.articles();
    const sel = $("#cfDoiArticle");
    sel.innerHTML = arts.map((a) => `<option value="${esc(a.key)}">${esc(a.title.length > 80 ? a.title.slice(0, 79) + "…" : a.title)}</option>`).join("");
    if (st.article) sel.value = st.article;
    $("#cfDoiInput").value = "";
    $("#cfDoiError").hidden = true;
    $("#cfDoiSave").disabled = !arts.length;
    $("#cfDoiDialog").hidden = false;
    $("#cfDoiInput").focus();
  }
  function closeDoi() {
    if ($("#cfDoiDialog").hidden) return;
    $("#cfDoiDialog").hidden = true;
    ctx.focusBack(doiOpener);
  }
  async function addByDoi(ev) {
    ev.preventDefault();
    if (adding) return;
    const doi = $("#cfDoiInput").value.trim(), article = $("#cfDoiArticle").value;
    const error = $("#cfDoiError");
    error.hidden = true;
    if (!doi) { error.textContent = t("cf.doi_empty"); error.hidden = false; return; }
    adding = true;
    $("#cfDoiSave").setAttribute("aria-disabled", "true");
    try {
      const added = await ctx.invoke("add_citation_by_doi", { article_key: article, doi });
      closeDoi();
      await load();
      const shown = rows.has(added.article_key + "\u0001" + added.citing_id);
      ctx.toast(t(shown ? "cf.added" : "cf.added_hidden", { title: added.title }));
    } catch (e) {
      error.textContent = errText(e);
      error.hidden = false;
    } finally {
      adding = false;
      $("#cfDoiSave").removeAttribute("aria-disabled");
    }
  }

  async function output(command, btn) {
    btn.disabled = true;
    info("");
    [...noteTimers.keys()].forEach(flushNote);
    await saving; // a note typed just before is in the file too
    try {
      const path = await ctx.invoke(command, { filter: filter(), lang: window.I18N.lang });
      if (path) info(t(command.startsWith("export") ? "settings.exported" : "rep.done", { path }), false);
    } catch (e) { info(errText(e), true); }
    btn.disabled = false;
    btn.focus();
  }

  // ------------------------------------------------------------ wiring
  function init(context) {
    ctx = context;
    $("#cfYear").addEventListener("change", (e) => { st.year = e.target.value; load(); });
    $("#cfArticle").addEventListener("change", (e) => { st.article = e.target.value; load(); });
    let searchTimer = 0;
    $("#cfSearch").addEventListener("input", (e) => {
      clearTimeout(searchTimer);
      searchTimer = setTimeout(() => { st.query = e.target.value; redraw(); }, 150);
    });
    $("#cfTypesBtn").addEventListener("click", toggleTypes);
    $("#cfTypesMenu").addEventListener("change", () => {
      st.types = [...$("#cfTypesMenu").querySelectorAll("input:checked")].map((i) => i.value);
      load();
    });
    $("#cfSummary").addEventListener("click", (e) => {
      const b = e.target.closest("button[data-part]");
      if (!b) return;
      st.part = st.part === b.dataset.part ? "" : b.dataset.part;
      redraw();
    });
    $("#cfXlsx").addEventListener("click", (e) => output("export_citation_file_xlsx", e.currentTarget));
    $("#cfPdf").addEventListener("click", (e) => output("create_citation_file_pdf", e.currentTarget));
    $("#cfAdd").addEventListener("click", openDoi);

    const list = $("#cfList");
    const rowOf = (el) => rows.get(el.closest(".cf-row")?.dataset.k);
    list.addEventListener("click", (e) => {
      const a = e.target.closest("a[data-url]");
      if (a) { e.preventDefault(); ctx.openLink(a.dataset.url); return; }
      const b = e.target.closest("button[data-act]");
      if (!b) return;
      const act = b.dataset.act;
      if (act === "menu") { const r = rowOf(b); if (r) openMenu(b, r); }
      else if (act === "year") { const r = rowOf(b); if (r) openYear(r); }
      else if (act === "putin") { const r = rowOf(b); if (r) mark(r, { include: 1 }); }
      else if (act === "outs") {
        const key = b.dataset.key;
        if (!st.open.delete(key)) st.open.add(key);
        redraw();
        list.querySelector(`[data-act="outs"][data-key="${CSS.escape(key)}"]`)?.focus();
      } else if (act === "history") ctx.enableHistory();
      else if (act === "latest") { st.year = String(Math.max(...st.data.years_available)); load(); }
      else if (act === "clear") { st.part = ""; st.query = ""; $("#cfSearch").value = ""; redraw(); }
    });
    list.addEventListener("change", (e) => {
      const r = rowOf(e.target);
      if (!r) return;
      if (e.target.dataset.act === "idx") setIndex(r, e.target.value);
      else if (e.target.dataset.act === "ev") { r.evidence = e.target.checked; mark(r, { evidence: e.target.checked }, { reload: false }); }
    });
    list.addEventListener("input", (e) => { if (e.target.dataset.act === "note") noteLater(e.target.closest(".cf-row").dataset.k, e.target.value); });
    list.addEventListener("focusout", (e) => { if (e.target.dataset.act === "note") flushNote(e.target.closest(".cf-row").dataset.k); });
    list.addEventListener("keydown", (e) => {
      if (e.target.dataset.act === "note" && e.key === "Enter") { e.preventDefault(); flushNote(e.target.closest(".cf-row").dataset.k); }
    });

    const menu = $("#cfMenu");
    menu.addEventListener("click", (e) => { const b = e.target.closest("button[data-m]"); if (b) menuAct(b.dataset.m); });
    menu.addEventListener("keydown", (e) => {
      const items = [...menu.querySelectorAll("button")], i = items.indexOf(document.activeElement);
      if (e.key === "Escape" || e.key === "Tab") { e.preventDefault(); closeMenu(true); }
      else if (e.key === "ArrowDown" || e.key === "ArrowUp") { e.preventDefault(); items[(i + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length].focus(); }
    });
    $("#cfTypesWrap").addEventListener("keydown", (e) => { if (e.key === "Escape" && !$("#cfTypesMenu").hidden) { e.preventDefault(); closeTypes(true); } });
    $("#cfTypesWrap").addEventListener("focusout", (e) => { if (e.relatedTarget && !e.currentTarget.contains(e.relatedTarget)) closeTypes(false); });
    document.addEventListener("pointerdown", (e) => {
      if (!e.target.closest("#cfMenu, [data-act='menu']")) closeMenu(false);
      if (!e.target.closest("#cfTypesWrap")) closeTypes(false);
    });
    $(".content").addEventListener("scroll", () => closeMenu(false), { passive: true });

    ctx.modalKeys($("#cfYearDialog"), closeYear);
    $("#cfYearCancel").addEventListener("click", closeYear);
    $("#cfYearReset").addEventListener("click", () => { if (yearRow) saveYear(yearRow.work.year); });
    $("#cfYearForm").addEventListener("submit", (e) => {
      e.preventDefault();
      const y = Number($("#cfYearInput").value);
      if (!Number.isInteger(y) || y < 1900 || y > thisYear() + 2) { $("#cfYearError").textContent = t("cf.year_err"); $("#cfYearError").hidden = false; return; }
      saveYear(y);
    });
    ctx.modalKeys($("#cfDoiDialog"), closeDoi);
    $("#cfDoiCancel").addEventListener("click", closeDoi);
    $("#cfDoiForm").addEventListener("submit", addByDoi);
  }

  /** Data or language changed, or the view was opened. */
  function refresh() { if (visible()) load(); }
  /** Pending notes are written and open popups closed when the view is left. */
  function leave() { [...noteTimers.keys()].forEach(flushNote); closeMenu(false); closeTypes(false); }

  window.CitationFile = { init, refresh, leave, INDEXES, venueText, yearOf, idxName, typeName, reasonText };
})();
