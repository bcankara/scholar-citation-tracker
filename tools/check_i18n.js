"use strict";
// Checks the UI strings: TR and EN have the same keys, every key the UI code uses exists, and the period
// vocabulary has no abbreviations ("30G", "12A", "3Y"): ranges say "Son 30 gün" / "Last 30 days", grouping
// says "Günlük" / "Daily". Run: node tools/check_i18n.js (needs no packages).
const fs = require("fs");
const path = require("path");
const ui = path.join(__dirname, "..", "ui");
global.window = {};
new Function("window", fs.readFileSync(path.join(ui, "i18n.js"), "utf8"))(global.window);
const dict = window.I18N.dict;
let bad = 0;
const fail = (m) => { bad++; console.error("FAIL " + m); };

for (const k of Object.keys(dict.tr)) if (!(k in dict.en)) fail(`key only in tr: ${k}`);
for (const k of Object.keys(dict.en)) if (!(k in dict.tr)) fail(`key only in en: ${k}`);

// the English "count is 1" wording: the key exists, and every {placeholder} of a rule is one of the base text's
for (const [k, rules] of Object.entries(window.I18N.enOne)) {
  if (!(k in dict.en)) { fail(`EN_ONE key without a string: ${k}`); continue; }
  const names = new Set([...dict.en[k].matchAll(/\{(\w+)\}/g)].map((m) => m[1]));
  for (const [param, text] of rules) {
    if (!names.has(param)) fail(`EN_ONE ${k}: no {${param}} in the base text`);
    for (const m of text.matchAll(/\{(\w+)\}/g)) if (!names.has(m[1])) fail(`EN_ONE ${k}: unknown {${m[1]}}`);
  }
}

const used = new Set();
for (const f of ["app.js", "charts.js", "citers.js", "citers-lib.js", "yearheat.js", "report.js", "country-unlock.js", "milestones.js", "update.js", "release-notes.js", "blocked.js", "citation-file.js", "index.html", "update.html", "blocked.html"]) {
  const text = fs.readFileSync(path.join(ui, f), "utf8");
  for (const m of text.matchAll(/\bt\(\s*["'`]([a-z0-9_.]+)["'`]/g)) used.add(m[1]);
  for (const m of text.matchAll(/data-(?:i18n(?:-[a-z]+)?|hk)="([a-z0-9_.]+)"/g)) used.add(m[1]);
}
for (const k of used) {
  if (k.endsWith(".") || k.endsWith("_")) continue; // built at run time: "rep.c_" + id, "main.g_" + gran
  for (const l of ["tr", "en"]) if (!(k in dict[l])) fail(`missing ${l} key: ${k}`);
}
for (const id of ["trend", "period", "article", "index", "calendar", "dist", "citgeo", "citojp", "citfields", "citself"]) for (const l of ["tr", "en"]) if (!dict[l]["rep.c_" + id]) fail(`missing ${l} rep.c_${id}`);
for (const g of ["day", "month", "year"]) for (const l of ["tr", "en"]) if (!dict[l]["main.g_" + g]) fail(`missing ${l} main.g_${g}`);

// every milestone has a name, a tier text (plural and singular), a criterion and a category in both languages
const msKeys = ["first_citation", "independent_first", "citations", "h_index", "best_paper", "cited_articles", "yearly_peak", "citation_streak", "long_lived", "enduring_articles", "paper_streak", "countries", "paper_countries", "institutions", "cross_border", "languages", "fields", "paper_subfields", "cited_in_review", "cited_in_book", "cited_in_thesis", "cited_in_conference", "citing_venues", "independent_works", "citing_authors", "highly_cited_citing", "open_access_citing"];
for (const k of msKeys) for (const l of ["tr", "en"]) for (const p of ["ms.n_", "ms.t_", "ms.c_"]) if (!dict[l][p + k]) fail(`missing ${l} ${p}${k}`);
for (const k of msKeys) for (const l of ["tr", "en"]) if (!dict[l]["ms.t_" + k + "_one"]) fail(`missing ${l} ms.t_${k}_one`);
for (const k of ["nav.milestones", "ms.page_title", "ms.page_sub", "ms.not_yet", "ms.src_scholar", "ms.src_openalex_note", "ms.d_reached", "ms.d_not_reached", "ms.d_go", "ms.d_close", "ms.cat_stars", "ms.d_before", "ms.d_cited_article", "ms.d_items", "ms.d_more", "ms.d_loading", "ms.d_error", "ms.d_retry", "ms.note.scholar_no_citer", "nc.ms_renewed"]) for (const l of ["tr", "en"]) if (!dict[l][k]) fail(`missing ${l} ${k}`);
for (const k of ["an.tab_milestones", "ms.dots_label", "ms.round", "ms.cat_scholar", "ms.n_i10_index", "ms.n_continents", "ms.n_domains", "ms.n_distinct_years", "ms.n_early_echo"]) for (const l of ["tr", "en"]) if (k in dict[l]) fail(`removed key still present: ${l} ${k}`);
for (const c of ["start", "impact", "time", "reach", "fields", "type", "citers"]) for (const l of ["tr", "en"]) if (!dict[l]["ms.cat_" + c]) fail(`missing ${l} ms.cat_${c}`);
// the catalogue of the UI lists the same milestones, in the same order, as the one in src-tauri/src/milestones.rs
const msUi = fs.readFileSync(path.join(ui, "milestones.js"), "utf8");
const uiKeys = [...msUi.matchAll(/\{ key: "([a-z0-9_]+)", cat: "/g)].map((m) => m[1]);
if (uiKeys.join() !== msKeys.join()) fail(`ui/milestones.js catalogue differs: ${uiKeys.join()}`);
const msRs = fs.readFileSync(path.join(__dirname, "..", "src-tauri", "src", "milestones.rs"), "utf8");
const rsKeys = [...msRs.matchAll(/^    def\("([a-z0-9_]+)", "/gm)].map((m) => m[1]);
if (rsKeys.join() !== msKeys.join()) fail(`src-tauri/src/milestones.rs catalogue differs: ${rsKeys.join()}`);

for (const x of ["sci", "esci", "scopus", "trdizin", "other_int", "book_int", "book_nat", "none", "empty"]) for (const l of ["tr", "en"]) if (!dict[l]["cf.idx_" + x]) fail(`missing ${l} cf.idx_${x}`);
for (const x of ["article", "review", "book", "book-chapter", "editorial", "letter", "software-paper", "unknown", "preprint", "repository", "dissertation", "conference-paper", "dataset", "other"]) for (const l of ["tr", "en"]) if (!dict[l]["cf.type_" + x]) fail(`missing ${l} cf.type_${x}`);
for (const x of ["cf.warn_no_volume_issue", "cf.warn_not_reread", "cf.warn_no_year", "cf.why_self_orcid", "cf.why_self_name", "cf.why_self_user"]) for (const l of ["tr", "en"]) if (!dict[l][x]) fail(`missing ${l} ${x}`);

const abbr = /^\s*\d+\s?[A-Za-zÇĞİÖŞÜçğıöşü]\s*$/; // 30G, 12A, 3Y, 12M
for (const l of ["tr", "en"]) {
  for (const [k, v] of Object.entries(dict[l])) {
    if (abbr.test(v)) fail(`abbreviation in ${l} ${k}: "${v}"`);
    if (/^main\.r_/.test(k)) fail(`old range key still present: ${k}`);
  }
  for (const k of ["an.r_30d", "an.r_90d", "an.r_12m", "ris.d30", "ris.d90"]) {
    if (!/^(Son|Last) \d+ (gün|ay|days|months)$/.test(dict[l][k])) fail(`range label not spelled out: ${l} ${k} = "${dict[l][k]}"`);
  }
  for (const [k, want] of Object.entries({ "main.g_day": { tr: "Günlük", en: "Day" }, "main.g_month": { tr: "Aylık", en: "Month" }, "main.g_year": { tr: "Yıllık", en: "Year" } })) {
    if (dict[l][k] !== want[l]) fail(`grouping label ${l} ${k} = "${dict[l][k]}", expected "${want[l]}"`);
  }
}
// no range selector may hold a calendar-month label such as "30 gün" next to "Aylık"
console.log(`${Object.keys(dict.tr).length} keys per language, ${used.size} used in code, ${bad} problems`);
process.exit(bad ? 1 : 0);
