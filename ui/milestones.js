"use strict";
/* Milestones: what the profile has reached (citations, h-index, how many countries cite it, ...).
   The data comes from get_milestones (src-tauri/src/milestones.rs); this file only turns it into text and
   markup: names, tier texts, date lines, the badges (pictures in ui/badges/, stars drawn here), the cells of the Milestones page, the rows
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
    { key: "citations", cat: "impact", tiers: [100, 1000, 5000, 15000, 40000], src: "scholar" },
    { key: "h_index", cat: "impact", tiers: [5, 15, 35, 60, 85], src: "scholar" },
    { key: "best_paper", cat: "impact", tiers: [50, 250, 1000, 5000], src: "scholar" },
    { key: "cited_articles", cat: "impact", tiers: [5, 20, 75], src: "scholar" },
    { key: "yearly_peak", cat: "impact", tiers: [50, 250, 1000, 2500], src: "scholar" },
    { key: "citation_streak", cat: "time", tiers: [5, 10, 20, 30], src: "scholar" },
    { key: "long_lived", cat: "time", tiers: [10, 20, 30], src: "openalex" },
    { key: "enduring_articles", cat: "time", tiers: [5, 20, 50], src: "openalex" },
    { key: "paper_streak", cat: "time", tiers: [5, 10, 20], src: "openalex" },
    { key: "countries", cat: "reach", tiers: [10, 50, 120], src: "openalex" },
    { key: "paper_countries", cat: "reach", tiers: [10, 40, 100], src: "openalex" },
    { key: "institutions", cat: "reach", tiers: [50, 300, 1500, 5000], src: "openalex" },
    { key: "cross_border", cat: "reach", tiers: [10, 75, 500, 2500], src: "openalex" },
    { key: "languages", cat: "reach", tiers: [3, 8, 20], src: "openalex" },
    { key: "fields", cat: "fields", tiers: [5, 15, 22], src: "openalex" },
    { key: "paper_subfields", cat: "fields", tiers: [5, 20, 50], src: "openalex" },
    { key: "cited_in_review", cat: "type", tiers: [3, 15, 75, 500], src: "openalex" },
    { key: "cited_in_book", cat: "type", tiers: [1, 5, 25, 250], src: "openalex" },
    { key: "cited_in_thesis", cat: "type", tiers: [3, 15, 75, 500], src: "openalex" },
    { key: "cited_in_conference", cat: "type", tiers: [3, 15, 75, 500], src: "openalex" },
    { key: "citing_venues", cat: "type", tiers: [50, 500, 2500], src: "openalex" },
    { key: "independent_works", cat: "citers", tiers: [50, 400, 2500, 10000], src: "openalex" },
    { key: "citing_authors", cat: "citers", tiers: [250, 1500, 10000, 50000], src: "openalex" },
    { key: "highly_cited_citing", cat: "citers", tiers: [500, 2500, 10000], src: "openalex" },
    { key: "open_access_citing", cat: "citers", tiers: [50, 400, 2500, 10000], src: "openalex" },
  ];
  const CATEGORIES = ["start", "impact", "time", "reach", "fields", "type", "citers"];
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
  function dateLine(it, short) {
    if (it.source === "openalex") {
      const when = monthYear(it.evidence_date, it.evidence_precision);
      return when ? (short ? when : `${when} · ${t("ms.src_openalex")}`) : "";
    }
    if (it.before_tracking) return t(short ? "ms.d_before" : "ms.before_tracking");
    if (it.observed_at) {
      const d = new Date(it.observed_at);
      if (!isNaN(d)) {
        const day = d.toLocaleDateString(I.locale, { day: "numeric", month: "short", year: "numeric" });
        return short ? day : t("ms.observed", { date: day });
      }
    }
    return "";
  }

  // ---------------------------------------------------------------- where a milestone leads
  /** The place that shows the evidence: a section of Analysis > Citing works, another tab, or the citing list. */
  function target(key) {
    switch (key) {
      case "countries": case "paper_countries": case "cross_border": return { tab: "citers", sec: "countries" };
      case "institutions": return { tab: "citers", sec: "institutions" };
      case "fields": case "paper_subfields": return { tab: "citers", sec: "fields" };
      case "cited_in_review": case "cited_in_book": case "cited_in_thesis": case "cited_in_conference": case "open_access_citing": return { tab: "citers", sec: "types" };
      case "citing_venues": return { tab: "citers", sec: "venues" };
      case "independent_first": case "independent_works": case "citing_authors": return { tab: "citers", sec: "who" };
      case "highly_cited_citing": return { tab: "citers", sec: "influential" };
      case "long_lived": case "enduring_articles": case "paper_streak": case "languages": return { page: "citing" };
      case "h_index": case "best_paper": case "cited_articles": return { tab: "indices" };
      default: return { tab: "trend" }; // first_citation, citations, yearly_peak, citation_streak
    }
  }

  // ---------------------------------------------------------------- badges
  /** How many tiers of the milestone were reached (0 = none). */
  const reachedOf = (it) => (it ? Math.max(0, it.tiers.indexOf(it.tier) + 1) : 0);
  /** Star outline on a unit circle (outer radius 1). */
  const STAR = (() => {
    const p = [];
    for (let i = 0; i < 10; i++) { const r = i % 2 ? 0.46 : 1, a = -Math.PI / 2 + i * Math.PI / 5; p.push((r * Math.cos(a)).toFixed(3) + " " + (r * Math.sin(a)).toFixed(3)); }
    return "M" + p.join("L") + "Z";
  })();
  const starPath = (x, y, s, cls) => `<path class="${cls}" d="${STAR}" transform="translate(${x.toFixed(1)} ${y.toFixed(1)}) scale(${s})" stroke-width="${(1.3 / s).toFixed(3)}" stroke-linejoin="round"/>`;

  /** Stars (reached, total) of the items of one category. */
  function categoryStars(cat, items) {
    let on = 0, all = 0;
    for (const d of CATALOG) {
      if (d.cat !== cat) continue;
      all += d.tiers.length;
      on += reachedOf((items || []).find((x) => x.key === d.key));
    }
    return { on, all };
  }

  /** Stars as a small flat row (Panel card), 12 px high: one star per tier. */
  function starsRowHtml(it) {
    const d = def(it.key), n = d.tiers.length, on = reachedOf(it);
    let g = "";
    for (let i = 0; i < n; i++) g += starPath(7 + i * 14, 7, 6, i < on ? "ms-star on" : "ms-star");
    return `<svg class="ms-stars-row ms-c-${d.cat}" viewBox="0 0 ${n * 14} 14" width="${n * 14}" height="14" aria-hidden="true" focusable="false">${g}</svg>`;
  }

  /** The badge: the generated picture of the milestone (a light and a dark one, the theme picks; a missing dark
   *  picture falls back to the light one) and, when `o.plate` is on, the plate with one star per tier below it.
   *  All tiers reached: a check mark at the edge. Not reached: the same picture, grey and faded, with empty stars.
   *  The picture is round (CSS), the rest is SVG in the same box. */
  function badgeHtml(it, size, o = {}) {
    const d = def(it ? it.key : o.key);
    if (!d) return "";
    const reached = reachedOf(it);
    const plate = o.plate ?? size >= 60;
    const src = (theme) => `badges/${theme}/${d.key}.png`;
    const imgs = `<img class="ms-img ms-img-light" src="${src("light")}" alt="" draggable="false"><img class="ms-img ms-img-dark" src="${src("dark")}" alt="" draggable="false">`;
    if (!plate) return `<span class="ms-bw ms-bw-flat${reached ? "" : " is-off"}" style="--bs:${size}px">${imgs}</span>`;
    const n = d.tiers.length;
    const cw = 18, w = n * cw + 8, x0 = 62 - w / 2, y0 = 106, h = 20;
    let g = `<rect class="ms-plate" x="${x0}" y="${y0}" width="${w}" height="${h}" rx="10"/>`;
    for (let i = 1; i < n; i++) g += `<path class="ms-sep" d="M${x0 + 4 + i * cw} ${y0 + 5}v${h - 10}"/>`;
    for (let i = 0; i < n; i++) {
      const fresh = o.pop && i === reached - 1;
      g += starPath(x0 + 4 + cw * (i + 0.5), y0 + h / 2 + 0.6, 6, "ms-star" + (i < reached ? " on" : "") + (fresh ? " ms-pop" : ""));
    }
    if (reached && reached >= n) g += `<g class="ms-done"><circle cx="101" cy="14" r="10"/><path d="M96.5 14.2l3.3 3.4 5.9-6.4"/></g>`;
    return `<span class="ms-bw ms-c-${d.cat}${reached ? "" : " is-off"}" style="--bs:${size}px">${imgs}<svg class="ms-ov" viewBox="12 -4 100 130" aria-hidden="true" focusable="false">${g}</svg></span>`;
  }

  // A dark picture that does not load falls back to the light one (the page's CSP forbids an inline onerror).
  document.addEventListener("error", (e) => {
    const im = e.target;
    if (im && im.classList && im.classList.contains("ms-img-dark") && !im.dataset.fb) { im.dataset.fb = "1"; im.src = im.src.replace("/badges/dark/", "/badges/light/"); }
  }, true);

  // ---------------------------------------------------------------- markup
  /** One cell of the Milestones page: the seal, the name, the tier and where the date comes from. */
  function cellHtml(it, nf) {
    const date = dateLine(it, true);
    return `<button type="button" class="ms-cell" data-ms-open="${esc(it.key)}" aria-label="${esc(name(it.key) + ", " + [tierText(it.key, it.tier, nf), dateLine(it)].filter(Boolean).join(", "))}">
      <span class="ms-cell-badge">${badgeHtml(it, 72)}</span>
      <span class="ms-name body-strong">${esc(name(it.key))}</span>
      <span class="ms-tier">${esc(tierText(it.key, it.tier, nf))}</span>
      <span class="ms-date caption secondary" title="${esc(dateLine(it))}">${esc(date)}</span>
    </button>`;
  }

  /** A milestone not reached yet: the outline and a faded name; the criterion is its tooltip. */
  function offCellHtml(d) {
    return `<button type="button" class="ms-cell ms-cell-off" data-ms-open="${esc(d.key)}" title="${esc(t("ms.c_" + d.key))}" aria-label="${esc(name(d.key) + ". " + t("ms.c_" + d.key))}">
      <span class="ms-cell-badge">${badgeHtml(null, 72, { key: d.key })}</span>
      <span class="ms-name">${esc(name(d.key))}</span>
    </button>`;
  }

  /** One row of the Panel card. */
  function rowHtml(it, nf) {
    return `<button type="button" class="ms-row" data-ms="${esc(it.key)}" data-ms-id="${esc(it.key)}" title="${esc(t("ms.go_title"))}">
      <span class="ms-row-badge">${badgeHtml(it, 44)}</span>
      <span class="ms-row-tx"><span class="ms-name body-strong">${esc(name(it.key))}</span><span class="ms-row-l2"><span class="ms-tier">${esc(tierText(it.key, it.tier, nf))}</span>${starsRowHtml(it)}</span></span>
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
      ? groups.map((g) => {
        const s = categoryStars(g.cat, items);
        return `<section class="ms-group" aria-labelledby="msCat-${g.cat}">
      <h2 class="ms-cat body-strong" id="msCat-${g.cat}">${esc(catName(g.cat))}<span class="ms-cat-sum caption secondary"> · ${esc(t("ms.cat_stars", { on: nf.format(s.on), all: nf.format(s.all) }))}</span></h2>
      <div class="ms-grid">${g.items.map((it) => cellHtml(it, nf)).join("")}</div>
    </section>`;
      }).join("")
      : `<div class="card empty ms-empty"><div class="empty-icon icon">&#xE7C1;</div><p>${esc(t("ms.empty"))}</p></div>`;
    const off = notYet(items);
    const tail = off.length ? `<section class="ms-group ms-notyet" aria-labelledby="msCat-notyet">
      <h2 class="ms-cat body-strong" id="msCat-notyet">${esc(t("ms.not_yet"))}</h2>
      <div class="ms-grid">${off.map(offCellHtml).join("")}</div>
    </section>` : "";
    return head + tail;
  }

  // ---------------------------------------------------------------- the detail dialog
  const CITATION_METRIC = new Set(["citations", "h_index", "best_paper", "cited_articles", "yearly_peak", "citation_streak", "highly_cited_citing"]);
  const flag = (code) => (window.CountryUnlock ? window.CountryUnlock.flagHtml(code, "flag-xs") : esc(code));
  const L = () => window.CitersLib && window.CitersLib.names;

  /** "Mart 2023" / "12 Mar 2023" / before tracking / not reached. */
  function tierDate(tr, src) {
    if (!tr.reached) return t("ms.d_not_reached");
    if (tr.before_tracking) return t("ms.d_before");
    if (!tr.date) return "";
    const p = parts(tr.date);
    if (src === "scholar" && p && p.m && /^\d{4}-\d{2}-\d{2}/.test(tr.date)) {
      return new Date(p.y, p.m - 1, Number(tr.date.slice(8, 10))).toLocaleDateString(I.locale, { day: "numeric", month: "short", year: "numeric" });
    }
    return monthYear(tr.date, tr.precision);
  }

  const linkAttr = (url) => (url ? ` data-ms-url="${esc(url)}" role="link" tabindex="0"` : "");
  const flags = (w) => (w.countries || []).slice(0, 6).map(flag).join("");

  /** A citing work: title, venue, year, flags; and the article of the user it cites. */
  function workHtml(w, article) {
    const meta = [w.venue, w.year > 0 ? w.year : ""].filter(Boolean).join(" · ");
    const arts = article ? [article] : (w.articles || []);
    const cites = arts.slice(0, 1).map((a) => `<span class="ms-ev-art"${linkAttr(a.url)}>${esc(t("ms.d_cited_article"))} ${esc(a.title)}</span>`).join("");
    return `<span class="ms-ev"><span class="ms-ev-title"${linkAttr(w.url)}>${esc(w.title || t("ms.d_untitled"))}</span>${meta || (w.countries || []).length ? `<span class="ms-ev-meta caption secondary">${esc(meta)}<span class="ms-flags">${flags(w)}</span></span>` : ""}${cites}</span>`;
  }
  function articleHtml(a) {
    const meta = [a.year, a.citations != null ? t("ms.t_citations", { n: a.citations }) : ""].filter(Boolean).join(" · ");
    return `<span class="ms-ev"><span class="ms-ev-title"${linkAttr(a.url)}>${esc(a.title)}</span>${meta ? `<span class="ms-ev-meta caption secondary">${esc(meta)}</span>` : ""}</span>`;
  }

  function labelHtml(key, label) {
    if (label == null || label === "") return "";
    const n = L();
    if (key === "countries" || key === "paper_countries") return `<span class="ms-lb">${flag(label)}<span>${esc(window.COUNTRIES.name(label, I.lang))}</span></span>`;
    if (key === "languages" && n) return `<span class="ms-lb"><span>${esc(n.langName(label))}</span></span>`;
    if ((key === "fields" || key === "paper_subfields") && n) return `<span class="ms-lb"><span>${esc(n.fieldName(label))}</span></span>`;
    return `<span class="ms-lb"><span>${esc(label)}</span></span>`;
  }
  function metricText(key, m, nf) {
    if (m == null) return "";
    if (key === "long_lived") return t("ms.t_long_lived", { n: nf.format(m) });
    if (CITATION_METRIC.has(key)) return t("ms.t_citations", { n: nf.format(m) });
    return nf.format(m);
  }
  function itemHtml(key, x, nf) {
    const body = x.work ? workHtml(x.work, x.article) : x.article ? articleHtml(x.article) : "";
    const metric = metricText(key, x.metric, nf);
    return `<li class="ms-item">${labelHtml(key, x.label)}${body}${metric ? `<span class="ms-metric caption secondary">${esc(metric)}</span>` : ""}</li>`;
  }

  function tierRowHtml(key, tier, tr, src, nf) {
    const on = !!(tr && tr.reached);
    const ev = tr && on ? (tr.work ? workHtml(tr.work, tr.article) : tr.article ? articleHtml(tr.article) : "") : "";
    const star = `<svg class="ms-dt-star${on ? " on" : ""}" viewBox="-8 -8 16 16" width="16" height="16" aria-hidden="true">${starPath(0, 0.4, 6.4, "ms-star" + (on ? " on" : ""))}</svg>`;
    return `<li class="${on ? "on" : "off"}">${star}<span class="ms-dt-text">${esc(tierText(key, tier, nf))}</span><span class="ms-dt-state caption secondary">${esc(tr ? tierDate(tr, src) : t("ms.d_not_reached"))}</span>${ev ? `<div class="ms-dt-ev">${ev}</div>` : ""}</li>`;
  }

  /** The detail dialog of a milestone: `it` is the earned item, or null when the milestone was not reached; `dd` the
   *  state of get_milestone_detail: { status: "loading" | "error" | "ok", data }. */
  function detailHtml(key, it, nf, dd) {
    const d = def(key);
    const data = dd && dd.status === "ok" ? dd.data : null;
    const tierRows = d.tiers.map((x, i) => tierRowHtml(key, x, data ? data.tiers[i] : (i < reachedOf(it) ? { reached: true, date: null } : null), d.src, nf)).join("");
    let more = "";
    if (dd && dd.status === "loading") more = `<p class="caption secondary ms-d-state">${esc(t("ms.d_loading"))}</p>`;
    else if (dd && dd.status === "error") more = `<p class="caption ms-d-state ms-d-err">${esc(t("ms.d_error"))} <button type="button" class="btn" id="msDRetry" data-ms-retry="${esc(key)}"><span>${esc(t("ms.d_retry"))}</span></button></p>`;
    else if (data) {
      const shown = data.items.length;
      if (shown && !(d.tiers.length === 1 && shown === 1 && data.tiers[0] && data.tiers[0].work)) {
        more = `<h3 class="body-strong ms-d-h">${esc(t("ms.d_items", { n: nf.format(data.total_items) }))}</h3>
        <ul class="ms-items">${data.items.map((x) => itemHtml(key, x, nf)).join("")}</ul>`;
        if (data.total_items > shown) more += `<button type="button" class="btn ms-d-more" data-ms-go="${esc(key)}"><span>${esc(t("ms.d_more", { n: nf.format(data.total_items - shown) }))}</span></button>`;
      }
      if (data.note && I.dict[I.lang][data.note]) more += `<p class="caption secondary ms-d-note">${esc(t(data.note))}</p>`;
    }
    const note = d.src === "scholar" ? t("ms.src_scholar") : t("ms.src_openalex_note");
    return `<button type="button" class="btn btn-icon ms-d-close" id="msDClose" aria-label="${esc(t("ms.d_close"))}"><span class="icon">&#xE711;</span></button>
      <div class="ms-d-head">
        <div class="ms-d-badge">${badgeHtml(it, 120, { key })}</div>
        <div class="ms-d-info">
          <h2 class="subtitle ms-d-name" id="msDName">${esc(name(key))}</h2>
          ${it ? `<div class="ms-d-tier body-strong">${esc(tierText(key, it.tier, nf))}</div>${dateLine(it) ? `<div class="caption secondary">${esc(dateLine(it))}</div>` : ""}` : ""}
          <p class="ms-d-crit">${esc(t("ms.c_" + key))}</p>
          <div class="caption secondary ms-d-src">${esc(note)}</div>
        </div>
      </div>
      <ul class="ms-d-tiers ms-c-${d.cat}" aria-label="${esc(t("ms.tiers_label"))}">${tierRows}</ul>
      ${more}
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

  window.Milestones = { CATALOG, CATEGORIES, name, catName, tierText, dateLine, target, badgeHtml, cellHtml, rowHtml, grouped, latest, notYet, pageHtml, detailHtml, criteriaHtml, playGroups, monthYear, categoryStars };
})();
