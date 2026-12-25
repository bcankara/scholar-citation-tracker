"use strict";
// Checks update-notes/<version>.md, the text the app shows on its update screens (the release workflow puts it
// into latest.json). It must exist for the version being built, in Turkish and in English, with a heading and
// bullets in both. Versions up to 2.2.0 show the first 600 characters only, so each part has to fit in that.
// Run: node tools/check_update_notes.js (needs no packages).
const fs = require("fs");
const path = require("path");
const root = path.join(__dirname, "..");
const LIMIT = 600;
global.window = {};
new Function("window", fs.readFileSync(path.join(root, "ui", "release-notes.js"), "utf8"))(global.window);
const { section, blocks } = window.SCTReleaseNotes;

let bad = 0;
const fail = (m) => { bad++; console.error("FAIL " + m); };
const eq = (got, want, what) => { if (JSON.stringify(got) !== JSON.stringify(want)) fail(`${what}: ${JSON.stringify(got)}`); };

// the parser itself
const sample = "# 1.0\r\n\r\n## Türkçe\r\n\r\n### Yeni\r\n- **Bir:** iki\r\n  üç\r\n\r\n## English\r\n\r\n### New\r\n- one\r\n\r\nend\r\n";
eq(blocks(section(sample, "tr")), [{ h: "Yeni" }, { li: "**Bir:** iki üç" }], "Turkish part");
eq(blocks(section(sample, "en")), [{ h: "New" }, { li: "one" }, { p: "end" }], "English part");
eq(section("## English\n- x", "tr"), "- x", "missing language falls back to English");
eq(section("plain text", "tr"), "plain text", "notes without parts");
eq(section(null, "tr"), "", "no notes");

const version = JSON.parse(fs.readFileSync(path.join(root, "src-tauri", "tauri.conf.json"), "utf8")).version;
const file = path.join(root, "update-notes", version + ".md");
const sizes = [];
if (!fs.existsSync(file)) fail(`update-notes/${version}.md is missing`);
else {
  const text = fs.readFileSync(file, "utf8").replace(/\r/g, "");
  if (/[—–]/.test(text)) fail("a dash (— or –) in the text");
  const count = {};
  for (const [lang, name] of [["tr", "Türkçe"], ["en", "English"]]) {
    if (!new RegExp(`^## ${name}$`, "m").test(text)) { fail(`no "## ${name}" part`); continue; }
    const part = section(text, lang), list = blocks(part);
    if (!list.some((b) => b.h) || !list.some((b) => b.li)) fail(`${name}: a heading and bullets are expected`);
    count[lang] = list.map((b) => Object.keys(b)[0]).join();
    const plain = part.replace(/^#{1,6}\s*/gm, "").replace(/\*\*/g, "").trim(); // what 2.2.0 shows
    sizes.push(`${lang} ${plain.length}`);
    if (plain.length > LIMIT) fail(`${name}: ${plain.length} characters, at most ${LIMIT}`);
  }
  if (count.tr !== count.en) fail("the two languages do not have the same headings and bullets");
}
console.log(bad ? `${bad} problem(s)` : `update notes ${version} ok (characters: ${sizes.join(", ")})`);
process.exit(bad ? 1 : 0);
