"use strict";
/* Milestones: what the profile has reached (citations, h-index, how many countries cite it, ...).
   The data comes from get_milestones (src-tauri/src/milestones.rs); this file only turns it into text and
   markup: names, tier texts, date lines, the cards of the Analysis tab, the rows of the Panel card, the
   criteria list and the place a milestone points to. Nothing here counts or compares anything. */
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

  // ---------------------------------------------------------------- icons: thin line shapes on a 16 x 16 grid
  const CAT_ICON = {
    start: '<path d="M4 14V2.4"/><path d="M4 3h8.2l-2 3 2 3H4"/>',
    scholar: '<path d="M2.4 13.6h11.2"/><path d="M4.5 13.6V9M8 13.6V6M11.5 13.6V3.4"/>',
    reach: '<circle cx="8" cy="8" r="5.8"/><path d="M2.2 8h11.6"/><path d="M8 2.2c1.6 1.7 2.4 3.6 2.4 5.8S9.6 12.1 8 13.8C6.4 12.1 5.6 10.2 5.6 8S6.4 3.9 8 2.2z"/>',
    fields: '<rect x="2.4" y="2.4" width="4.6" height="4.6" rx="1"/><rect x="9" y="2.4" width="4.6" height="4.6" rx="1"/><rect x="2.4" y="9" width="4.6" height="4.6" rx="1"/><rect x="9" y="9" width="4.6" height="4.6" rx="1"/>',
    time: '<circle cx="8" cy="8" r="5.8"/><path d="M8 4.5v3.7l2.4 1.4"/>',
  };
  const ICONS = {
    first_citation: CAT_ICON.start,
    independent_first: '<circle cx="6" cy="5.4" r="2.4"/><path d="M2.2 13.4c0-2.4 1.7-3.9 3.8-3.9"/><path d="M9 11.2l1.7 1.7 3-3.5"/>',
    citations: '<path d="M3.2 11.8V8.6c0-1.9.9-3.2 2.8-3.8"/><path d="M3.2 8.6H6v3.2H3.2z"/><path d="M9.2 11.8V8.6c0-1.9.9-3.2 2.8-3.8"/><path d="M9.2 8.6H12v3.2H9.2z"/>',
    h_index: '<path d="M4.6 2.4v11.2"/><path d="M4.6 8.2c.6-1.6 1.8-2.4 3.2-2.4 1.9 0 3 1.2 3 3.2v4.6"/>',
    i10_index: '<circle cx="4.4" cy="3.6" r=".75" fill="currentColor" stroke="none"/><path d="M4.4 6.2v7.4"/><ellipse cx="10.6" cy="9.8" rx="2.4" ry="3.8"/>',
    cited_articles: '<path d="M4 2h4.4L12 5.6V14H4z"/><path d="M8.4 2v3.6H12"/><path d="M6.2 9h3.6M6.2 11.4h3.6"/>',
    countries: CAT_ICON.reach,
    continents: '<path d="M2.4 4.2 6 2.6l4 1.6 3.6-1.6v9.2L10 13.4l-4-1.6-3.6 1.6z"/><path d="M6 2.6v9.2M10 4.2v9.2"/>',
    institutions: '<path d="M2.6 13.6h10.8"/><path d="M3.8 13.6V6.4L8 3.2l4.2 3.2v7.2"/><path d="M6.2 13.6v-3.4h3.6v3.4"/>',
    languages: '<path d="M2.6 3.2h10.8v7H7.4l-2.8 2.6v-2.6H2.6z"/><path d="M5 6h6M5 8.2h3.6"/>',
    fields: CAT_ICON.fields,
    domains: '<circle cx="8" cy="8" r="5.8"/><path d="M8 2.2v11.6M2.2 8h11.6"/>',
    cited_in_review: '<path d="M5.4 2.6h7.2v8.6"/><path d="M3.4 4.6h7.2v8.8H3.4z"/><path d="M5.4 7.6h3.2M5.4 10h3.2"/>',
    cited_in_book: '<path d="M3 3.2c1.8-.6 3.6-.4 5 .8 1.4-1.2 3.2-1.4 5-.8v9.4c-1.8-.6-3.6-.4-5 .8-1.4-1.2-3.2-1.4-5-.8z"/><path d="M8 4v9.4"/>',
    cited_in_thesis: '<path d="M1.8 6.2 8 3.2l6.2 3L8 9.2z"/><path d="M4.2 7.8v3.1c1.2 1.3 5.4 1.3 7.6 0V7.8"/><path d="M14.2 6.2v4"/>',
    distinct_years: '<rect x="2.2" y="3.2" width="11.6" height="10.6" rx="1.2"/><path d="M2.2 6.4h11.6M5.4 1.8v2.6M10.6 1.8v2.6"/>',
    long_lived: '<path d="M4.2 2.4h7.6M4.2 13.6h7.6"/><path d="M4.8 2.4c0 3 3.2 3.6 3.2 5.6s-3.2 2.6-3.2 5.6"/><path d="M11.2 2.4c0 3-3.2 3.6-3.2 5.6s3.2 2.6 3.2 5.6"/>',
    early_echo: '<circle cx="4.6" cy="8" r="1.2" fill="currentColor" stroke="none"/><path d="M7.6 5.2a4 4 0 0 1 0 5.6"/><path d="M10.4 3.2a7 7 0 0 1 0 9.6"/>',
  };
  const svg = (paths, cls) => `<svg class="ms-svg${cls ? " " + cls : ""}" viewBox="0 0 16 16" width="1em" height="1em" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">${paths}</svg>`;
  const iconHtml = (key, cls) => svg(ICONS[key] || CAT_ICON[(def(key) || {}).cat] || CAT_ICON.start, cls);
  const catIconHtml = (cat, cls) => svg(CAT_ICON[cat] || CAT_ICON.start, cls);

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

  // ---------------------------------------------------------------- markup
  const dotsHtml = (it) => {
    const k = it.tiers.indexOf(it.tier) + 1;
    const label = t("ms.dots_label", { k, n: it.tiers.length });
    return `<span class="ms-dots" role="img" aria-label="${esc(label)}">${it.tiers.map((x, i) => `<span class="ms-dot${i < k ? " on" : ""}"></span>`).join("")}</span>`;
  };

  /** One card of the Analysis tab. */
  function cardHtml(it, nf) {
    const note = it.source === "scholar" ? `<span class="ms-note caption secondary">${esc(t("ms.src_scholar"))}</span>` : "";
    return `<button type="button" class="ms-item" data-ms="${esc(it.key)}" title="${esc(t("ms.go_title"))}">
      <span class="ms-ico">${iconHtml(it.key)}</span>
      <span class="ms-body">
        <span class="ms-name body-strong">${esc(name(it.key))}</span>
        <span class="ms-tier">${esc(tierText(it.key, it.tier, nf))}</span>
        ${dotsHtml(it)}
        <span class="ms-date caption secondary">${esc(dateLine(it))}</span>
        ${note}
      </span>
    </button>`;
  }

  /** One row of the Panel card. */
  function rowHtml(it, nf) {
    return `<button type="button" class="ms-row" data-ms="${esc(it.key)}" data-ms-id="${esc(it.key)}" title="${esc(t("ms.go_title"))}">
      <span class="ms-ico ms-ico-sm">${iconHtml(it.key)}</span>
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

  /** The Analysis tab: cards by category, nothing for what was not reached. */
  function tabHtml(items, nf) {
    const groups = grouped(items);
    if (!groups.length) return `<div class="card empty ms-empty"><div class="empty-icon icon">&#xE7C1;</div><p>${esc(t("ms.empty"))}</p></div>`;
    return groups.map((g) => `<section class="ms-group" aria-labelledby="msCat-${g.cat}">
      <h2 class="ms-cat body-strong" id="msCat-${g.cat}">${catIconHtml(g.cat, "ms-cat-ico")}<span>${esc(catName(g.cat))}</span></h2>
      <div class="ms-grid">${g.items.map((it) => cardHtml(it, nf)).join("")}</div>
    </section>`).join("");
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

  window.Milestones = { CATALOG, CATEGORIES, name, catName, tierText, dateLine, target, iconHtml, catIconHtml, cardHtml, rowHtml, grouped, latest, tabHtml, criteriaHtml, playGroups, monthYear };
})();
