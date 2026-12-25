"use strict";
// Shows release notes: the part written in the UI language, with headings and bullets. The text comes
// from the update feed (update-notes/<version>.md), so it is only ever added as text, never as HTML.
(function () {
  const NAMES = { tr: "Türkçe", en: "English" };

  /** The "## Türkçe" or "## English" part; English when the language is missing, everything when there are no parts. */
  function section(notes, lang) {
    const text = String(notes || "").replace(/\r/g, "");
    const parts = text.split(/^##[ \t]+(Türkçe|English)[ \t]*$/m);
    const by = {};
    for (let i = 1; i < parts.length; i += 2) by[parts[i]] = parts[i + 1].trim();
    return by[NAMES[lang]] || by.English || text.trim();
  }

  /** Lines as blocks: { h } heading, { li } bullet, { p } paragraph. A wrapped line joins the block above it. */
  function blocks(text) {
    const out = [];
    let open = null;
    for (const raw of text.split("\n")) {
      const line = raw.trim();
      let m;
      if (!line) { open = null; continue; }
      if ((m = /^#{1,6}\s+(.*)$/.exec(line))) { out.push({ h: m[1] }); open = null; }
      else if ((m = /^[-*]\s+(.*)$/.exec(line))) { open = { li: m[1] }; out.push(open); }
      else if (open) { const k = "li" in open ? "li" : "p"; open[k] += " " + line; }
      else { open = { p: line }; out.push(open); }
    }
    return out;
  }

  /** Text with **bold** parts. */
  function inline(el, text) {
    text.split(/\*\*(.+?)\*\*/).forEach((part, i) => {
      if (!part) return;
      if (i % 2) { const b = document.createElement("strong"); b.textContent = part; el.append(b); } else el.append(part);
    });
    return el;
  }

  /** Fills `el` with the notes in the UI language; false when there is nothing to show. */
  function render(el, notes) {
    el.textContent = "";
    let list = null;
    for (const b of blocks(section(notes, window.I18N.lang))) {
      if ("li" in b) {
        if (!list) { list = document.createElement("ul"); el.append(list); }
        list.append(inline(document.createElement("li"), b.li));
        continue;
      }
      list = null;
      const node = document.createElement(b.h ? "h3" : "p");
      el.append(inline(node, b.h || b.p));
    }
    return el.childNodes.length > 0;
  }

  window.SCTReleaseNotes = { render, section, blocks };
})();
