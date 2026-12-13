"use strict";
/* Milestones: what the profile has reached (citations, h-index, how many countries cite it, ...).
   The data comes from get_milestones (src-tauri/src/milestones.rs); this file only turns it into text and
   markup: names, tier texts, date lines, the badges (ui/badges.js), the cells of the Milestones page, the rows
   of the Panel card, the detail dialog, the criteria list and the place a milestone points to. Nothing here
   counts or compares anything. */
(() => {
  const I = window.I18N;
  const t = (k, p) => I.t(k, p);
  const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

  /** Order of the catalogue (the same as src-tauri/src/milestones.rs) with the tiers of each milestone. */
  const CATALOG = [
    { key: "first_citation", cat: "start", tiers: [1], src: "scholar" },
    { key: "independent_first", cat: "start", tiers: [1], src: "openalex" },
    { key: "citations", cat: "scholar", tiers: [10, 50, 100, 250, 500, 1000, 2500, 5000, 10000], src: "scholar" },
    { key: "h_index", cat: "scholar", tiers: [5, 10, 20], src: "scholar" },
    { key: "i10_index", cat: "scholar", tiers: [1, 10, 25], src: "scholar" },
    { key: "cited_articles", cat: "scholar", tiers: [2, 5, 10], src: "scholar" },
    { key: "countries", cat: "reach", tiers: [5, 15, 30], src: "openalex" },
    { key: "continents", cat: "reach", tiers: [2, 4, 6], src: "openalex" },
    { key: "institutions", cat: "reach", tiers: [5, 25, 100], src: "openalex" },
    { key: "languages", cat: "reach", tiers: [2, 3, 4], src: "openalex" },
    { key: "fields", cat: "fields", tiers: [3, 6, 10], src: "openalex" },
    { key: "domains", cat: "fields", tiers: [4], src: "openalex" },
    { key: "cited_in_review", cat: "fields", tiers: [1], src: "openalex" },
    { key: "cited_in_book", cat: "fields", tiers: [1], src: "openalex" },
    { key: "cited_in_thesis", cat: "fields", tiers: [1], src: "openalex" },
    { key: "distinct_years", cat: "time", tiers: [3, 5, 10], src: "scholar" },
    { key: "long_lived", cat: "time", tiers: [5, 10, 15], src: "openalex" },
    { key: "early_echo", cat: "time", tiers: [1], src: "openalex" },
  ];
  const CATEGORIES = ["start", "scholar", "reach", "fields", "time"];
  const def = (key) => CATALOG.find((d) => d.key === key);

  // ---------------------------------------------------------------- texts
  const name = (key) => t("ms.n_" + key);
  const catName = (cat) => t("ms.cat_" + cat);
  /** "1.000 atıf", "15 ülke", "h 20" ... */
  function tierText(key, tier, nf) {
    const k = "ms.t_" + key;
    return t(tier === 1 ? k + "_one" : k, { n: nf ? nf.format(tier) : String(tier) });
  }

  function parts(date) {
    const m = /^(\d{4})(?:-(\d{2}))?/.exec(String(date || ""));
    return m ? { y: Number(m[1]), m: m[2] ? Number(m[2]) : 0 } : null;
  }
  /** "Mart 2023" (day or month precision: the day is not trusted) or "2023" (year precision). */
  function monthYear(date, precision) {
    const p = parts(date);
    if (!p) return "";
    if (precision === "year" || !p.m) return String(p.y);
    return new Date(p.y, p.m - 1, 1).toLocaleDateString(I.locale, { month: "long", year: "numeric" });
  }
  /** The date line of a milestone: where the date comes from is part of it. */
  function dateLine(it) {
    if (it.source === "openalex") {
      const when = monthYear(it.evidence_date, it.evidence_precision);
      return when ? `${when} · ${t("ms.src_openalex")}` : t("ms.date_unknown");
    }
    if (it.before_tracking) return t("ms.before_tracking");
    if (it.observed_at) {
      const d = new Date(it.observed_at);
      if (!isNaN(d)) return t("ms.observed", { date: d.toLocaleDateString(I.locale, { day: "numeric", month: "short", year: "numeric" }) });
    }
    return t("ms.date_unknown");
  }

  // ---------------------------------------------------------------- where a milestone leads
  /** The place that shows the evidence: a section of Analysis > Citing works, another tab, or the citing list. */
  function target(key) {
    switch (key) {
      case "countries": case "continents": return { tab: "citers", sec: "countries" };
      case "institutions": return { tab: "citers", sec: "institutions" };
      case "fields": case "domains": return { tab: "citers", sec: "fields" };
      case "cited_in_review": case "cited_in_book": case "cited_in_thesis": return { tab: "citers", sec: "types" };
      case "independent_first": return { tab: "citers", sec: "who" };
      case "long_lived": case "early_echo": case "languages": return { page: "citing" };
      case "h_index": case "i10_index": case "cited_articles": return { tab: "indices" };
      default: return { tab: "trend" }; // first_citation, citations, distinct_years
    }
  }

  // ---------------------------------------------------------------- badges
  /** How many tiers of the milestone were reached (0 = none). */
  const reachedOf = (it) => (it ? Math.max(0, it.tiers.indexOf(it.tier) + 1) : 0);
  /** The short value in the middle of a badge: only for milestones with several tiers. */
  function badgeValue(it, nf) {
    if (!it || it.tiers.length < 2) return "";
    const n = nf ? nf.format(it.tier) : String(it.tier);
    return it.key === "h_index" ? `h ${n}` : it.key === "i10_index" ? `i10 ${n}` : n;
  }
  /** The year along the lower ring: the year of the evidence or of the day it was seen; nothing for what was there before tracking. */
  function badgeYear(it) {
    if (!it || (it.source !== "openalex" && it.before_tracking)) return "";
    const p = parts(it.source === "openalex" ? it.evidence_date : it.observed_at);
    return p ? String(p.y) : "";
  }
  /** The seal of an earned milestone (`it`) or the outline of one not reached yet (`o.key`). This is the only place that asks
   *  window.MilestoneBadge for a picture, and every caller takes the returned markup as it is: the artwork behind it can be
   *  replaced (an <img>, tier slices and value as a separate overlay) without touching the pages. */
  function badgeHtml(it, size, o = {}) {
    const d = def(it ? it.key : o.key);
    if (!d || !window.MilestoneBadge) return "";
    return window.MilestoneBadge.badge({
      key: d.key, cat: d.cat, tiers: d.tiers, reached: reachedOf(it),
      value: o.value ? esc(badgeValue(it, o.nf)) : "", year: o.year === false ? "" : esc(badgeYear(it)), size,
    });
  }

  // ---------------------------------------------------------------- markup
  /** One cell of the Milestones page: the seal, the name, the tier and where the date comes from. */
  function cellHtml(it, nf) {
    return `<button type="button" class="ms-cell" data-ms-open="${esc(it.key)}" aria-label="${esc(name(it.key) + ", " + tierText(it.key, it.tier, nf))}">
      <span class="ms-cell-badge">${badgeHtml(it, 120, { value: true, nf })}</span>
      <span class="ms-name body-strong">${esc(name(it.key))}</span>
      <span class="ms-tier">${esc(tierText(it.key, it.tier, nf))}</span>
      <span class="ms-date caption secondary">${esc(dateLine(it))}</span>
    </button>`;
  }

  /** A milestone not reached yet: the outline and a faded name; the criterion is its tooltip. */
  function offCellHtml(d) {
    return `<button type="button" class="ms-cell ms-cell-off" data-ms-open="${esc(d.key)}" title="${esc(t("ms.c_" + d.key))}" aria-label="${esc(name(d.key) + ". " + t("ms.c_" + d.key))}">
      <span class="ms-cell-badge">${badgeHtml(null, 120, { key: d.key })}</span>
      <span class="ms-name">${esc(name(d.key))}</span>
    </button>`;
  }

  /** One row of the Panel card. */
  function rowHtml(it, nf) {
    return `<button type="button" class="ms-row" data-ms="${esc(it.key)}" data-ms-id="${esc(it.key)}" title="${esc(t("ms.go_title"))}">
      <span class="ms-row-badge">${badgeHtml(it, 44, { year: false })}</span>
      <span class="ms-row-tx"><span class="ms-name body-strong">${esc(name(it.key))}</span><span class="ms-tier">${esc(tierText(it.key, it.tier, nf))}</span></span>
      <span class="ms-date caption secondary">${esc(dateLine(it))}</span>
    </button>`;
  }

  /** The earned milestones grouped by category, in catalogue order; categories without one are left out. */
  function grouped(items) {
    const order = new Map(CATALOG.map((d, i) => [d.key, i]));
    const list = [...items].filter((x) => order.has(x.key)).sort((a, b) => order.get(a.key) - order.get(b.key));
    return CATEGORIES.map((cat) => ({ cat, items: list.filter((x) => x.category === cat) })).filter((g) => g.items.length);
  }

  /** The latest `n` earned milestones, newest first (the day the app saw it, else the day of the evidence). */
  function latest(items, n) {
    const order = new Map(CATALOG.map((d, i) => [d.key, i]));
    return [...items]
      .sort((a, b) => (b.sort_day || "").localeCompare(a.sort_day || "") || (order.get(a.key) ?? 99) - (order.get(b.key) ?? 99))
      .slice(0, n);
  }

  /** The catalogue entries without any reached tier. A milestone with some tiers reached is not among them. */
  const notYet = (items) => CATALOG.filter((d) => !items.some((x) => x.key === d.key));

  /** The Milestones page: what was reached, by category, then "Not yet" (outlines, no count, no progress). */
  function pageHtml(items, nf) {
    const groups = grouped(items);
    const head = groups.length
      ? groups.map((g) => `<section class="ms-group" aria-labelledby="msCat-${g.cat}">
      <h2 class="ms-cat body-strong" id="msCat-${g.cat}">${esc(catName(g.cat))}</h2>
      <div class="ms-grid">${g.items.map((it) => cellHtml(it, nf)).join("")}</div>
    </section>`).join("")
      : `<div class="card empty ms-empty"><div class="empty-icon icon">&#xE7C1;</div><p>${esc(t("ms.empty"))}</p></div>`;
    const off = notYet(items);
    const tail = off.length ? `<section class="ms-group ms-notyet" aria-labelledby="msCat-notyet">
      <h2 class="ms-cat body-strong" id="msCat-notyet">${esc(t("ms.not_yet"))}</h2>
      <div class="ms-grid">${off.map(offCellHtml).join("")}</div>
    </section>` : "";
    return head + tail;
  }

  /** The detail dialog of a milestone: `it` is the earned item, or null when the milestone was not reached. */
  function detailHtml(key, it, nf) {
    const d = def(key);
    const reached = reachedOf(it);
    const note = d.src === "scholar" ? t("ms.src_scholar") : t("ms.src_openalex_note");
    const tiers = d.tiers.map((x, i) => {
      const on = i < reached;
      return `<li class="${on ? "on" : "off"}"><span class="ms-dt-mark" aria-hidden="true">${on ? "&#10003;" : ""}</span><span class="ms-dt-text">${esc(tierText(key, x, nf))}</span><span class="ms-dt-state caption secondary">${esc(t(on ? "ms.d_reached" : "ms.d_not_reached"))}</span></li>`;
    }).join("");
    return `<button type="button" class="btn btn-icon ms-d-close" id="msDClose" aria-label="${esc(t("ms.d_close"))}"><span class="icon">&#xE711;</span></button>
      <div class="ms-d-badge">${badgeHtml(it, 180, { key, value: true, nf })}</div>
      <h2 class="subtitle ms-d-name" id="msDName">${esc(name(key))}</h2>
      ${it ? `<div class="ms-d-tier body-strong">${esc(tierText(key, it.tier, nf))}</div><div class="caption secondary">${esc(dateLine(it))}</div>` : ""}
      <div class="caption secondary ms-d-src">${esc(note)}</div>
      <p class="ms-d-crit">${esc(t("ms.c_" + key))}</p>
      <ul class="ms-d-tiers" aria-label="${esc(t("ms.tiers_label"))}">${tiers}</ul>
      ${it ? `<div class="modal-actions"><button type="button" class="btn btn-primary" id="msDGo" data-ms-go="${esc(key)}"><span>${esc(t("ms.d_go"))}</span></button></div>` : ""}`;
  }

  /** What each milestone counts and its tiers; no progress. */
  function criteriaHtml(nf) {
    return CATEGORIES.map((cat) => `<div class="ms-crit-group"><div class="body-strong ms-crit-cat">${esc(catName(cat))}</div><ul class="ms-crit">${CATALOG.filter((d) => d.cat === cat).map((d) => `<li>
      <span class="ms-crit-name">${esc(name(d.key))}</span>
      <span class="ms-crit-text">${esc(t("ms.c_" + d.key))}</span>
      <span class="ms-crit-tiers caption secondary">${esc(t("ms.tiers_label"))}: ${esc(d.tiers.map((x) => tierText(d.key, x, nf)).join(" · "))}</span>
    </li>`).join("")}</ul></div>`).join("");
  }

  /** What still has to be shown: per milestone its highest unseen tier (the lower ones are marked seen with it),
   *  oldest first. `tiers` lists every unseen tier of that milestone. */
  function playGroups(pending) {
    const by = new Map();
    for (const p of pending || []) {
      const g = by.get(p.key);
      if (!g) by.set(p.key, { ...p, tiers_unseen: [p.tier] });
      else { g.tiers_unseen.push(p.tier); if (p.tier > g.tier) Object.assign(g, p, { tiers_unseen: g.tiers_unseen }); }
    }
    const order = new Map(CATALOG.map((d, i) => [d.key, i]));
    return [...by.values()].sort((a, b) => String(a.observed_at || "").localeCompare(String(b.observed_at || "")) || (order.get(a.key) ?? 99) - (order.get(b.key) ?? 99));
  }

  window.Milestones = { CATALOG, CATEGORIES, name, catName, tierText, dateLine, target, badgeHtml, cellHtml, rowHtml, grouped, latest, notYet, pageHtml, detailHtml, criteriaHtml, playGroups, monthYear };
})();
