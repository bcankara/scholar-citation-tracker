"use strict";
/* Milestone badges (drawn by hand, nothing is fetched): one round seal per milestone, drawn as SVG. Every gradient and
   text path gets an id of its own, so any number of badges can share a page. The svg is decorative (aria-hidden):
   the cell or the dialog that holds it carries the name and the tier as text.
   - category colour (the same seal shape for all 18, so they read as one series)
   - guilloche ring (two interlaced rosettes) like a university seal
   - tier slices along the top of the ring (filled = reached)
   - the year it was reached along the bottom of the ring
   - a bold glyph and the current tier value in the centre
   Not reached: the same seal drawn as a thin outline only. */
(() => {
  const CAT_COLOR = {
    start: "#2F6FB3",
    scholar: "#6E4FB0",
    reach: "#1E8470",
    fields: "#B0612A",
    time: "#9A3B57",
  };

  // Glyphs on a 24 x 24 grid, drawn with a 1.9 stroke.
  const GLYPH = {
    first_citation: '<path d="M7 20V4"/><path d="M7 5h10l-2.4 3.6L17 12.2H7"/>',
    independent_first: '<circle cx="9.5" cy="8" r="3.2"/><path d="M3.8 19.5c0-3.4 2.5-5.6 5.7-5.6s4.3 1 5 2.2"/><path d="M14.5 17.2l2.3 2.3 4-4.6"/>',
    citations: '<path d="M4.5 17.5v-4.8c0-3 1.4-5 4.3-6"/><path d="M4.5 12.7h4.2v4.8H4.5z" fill="currentColor"/><path d="M13.5 17.5v-4.8c0-3 1.4-5 4.3-6"/><path d="M13.5 12.7h4.2v4.8h-4.2z" fill="currentColor"/>',
    h_index: '<path d="M7.5 3.5v17"/><path d="M7.5 12.2c1-2.4 2.8-3.6 4.9-3.6 2.9 0 4.6 1.9 4.6 4.9v7"/>',
    i10_index: '<circle cx="6.5" cy="5" r="1.2" fill="currentColor" stroke="none"/><path d="M6.5 9v11"/><ellipse cx="15.5" cy="14.5" rx="3.6" ry="5.6"/>',
    cited_articles: '<path d="M6 3h7l5 5v13H6z"/><path d="M13 3v5h5"/><path d="M9 13h6M9 16.5h6"/>',
    countries: '<circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17"/><path d="M12 3.5c2.3 2.4 3.5 5.3 3.5 8.5s-1.2 6.1-3.5 8.5c-2.3-2.4-3.5-5.3-3.5-8.5S9.7 5.9 12 3.5z"/>',
    continents: '<path d="M3.5 6.2 9 3.8l6 2.4 5.5-2.4v14L15 20.2l-6-2.4-5.5 2.4z"/><path d="M9 3.8v14M15 6.2v14"/>',
    institutions: '<path d="M3.5 20.5h17"/><path d="M5 20.5V10L12 5l7 5v10.5"/><path d="M9.2 20.5V15h5.6v5.5"/><path d="M12 9.2v.1"/>',
    languages: '<path d="M3.5 4.5h17v10.5h-9l-4.3 4v-4H3.5z"/><path d="M7.5 9h9M7.5 12h5.5"/>',
    fields: '<rect x="3.5" y="3.5" width="7" height="7" rx="1.6"/><rect x="13.5" y="3.5" width="7" height="7" rx="1.6"/><rect x="3.5" y="13.5" width="7" height="7" rx="1.6"/><rect x="13.5" y="13.5" width="7" height="7" rx="1.6"/>',
    domains: '<circle cx="12" cy="12" r="8.5"/><path d="M12 3.5v17M3.5 12h17"/><circle cx="12" cy="12" r="2.2" fill="currentColor"/>',
    cited_in_review: '<path d="M8 3.5h11v13"/><path d="M5 6.5h11v14H5z"/><path d="M8 11h5M8 14.5h5"/>',
    cited_in_book: '<path d="M3.5 5c2.8-1 5.6-.7 8.5 1.3 2.9-2 5.7-2.3 8.5-1.3v14c-2.8-1-5.6-.7-8.5 1.3C9.1 18.3 6.3 18 3.5 19z"/><path d="M12 6.3v14"/>',
    cited_in_thesis: '<path d="M2 9.5 12 5l10 4.5L12 14z"/><path d="M6 11.5v4.7c2 2 8 2 12 0v-4.7"/><path d="M22 9.5v5.5"/>',
    distinct_years: '<rect x="3.5" y="5" width="17" height="15.5" rx="1.8"/><path d="M3.5 9.5h17M8 3v4M16 3v4"/><path d="M7.5 13.5h2M11 13.5h2M14.5 13.5h2M7.5 16.8h2M11 16.8h2"/>',
    long_lived: '<path d="M6 3.5h12M6 20.5h12"/><path d="M7 3.5c0 4.6 5 5.4 5 8.5s-5 3.9-5 8.5"/><path d="M17 3.5c0 4.6-5 5.4-5 8.5s5 3.9 5 8.5"/><path d="M9.5 18.8h5" />',
    early_echo: '<circle cx="6" cy="12" r="1.8" fill="currentColor" stroke="none"/><path d="M10.2 8a5.6 5.6 0 0 1 0 8"/><path d="M14.2 5a10 10 0 0 1 0 14"/><path d="M18.2 2.6a13.5 13.5 0 0 1 0 18.8"/>',
  };

  function mix(hex, white) {
    const n = parseInt(hex.slice(1), 16);
    const c = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => Math.round(v + (255 - v) * white));
    return "#" + c.map((v) => v.toString(16).padStart(2, "0")).join("");
  }
  function shade(hex, dark) {
    const n = parseInt(hex.slice(1), 16);
    const c = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => Math.round(v * (1 - dark)));
    return "#" + c.map((v) => v.toString(16).padStart(2, "0")).join("");
  }

  const C = 60;
  const pt = (r, deg) => {
    const a = (deg - 90) * Math.PI / 180;
    return [C + r * Math.cos(a), C + r * Math.sin(a)];
  };
  const f = (n) => n.toFixed(2);

  /** Closed rosette: r = base + amp * sin(k * theta + phase). */
  function rosette(base, amp, k, phase) {
    let d = "";
    for (let i = 0; i <= 360; i += 2) {
      const th = i * Math.PI / 180;
      const r = base + amp * Math.sin(k * th + phase);
      const [x, y] = [C + r * Math.cos(th), C + r * Math.sin(th)];
      d += (i ? "L" : "M") + f(x) + " " + f(y);
    }
    return d + "Z";
  }

  /** Arc band segment between radii r1 < r2 from deg a to b (0 = top, clockwise). */
  function band(r1, r2, a, b) {
    const [x1, y1] = pt(r2, a), [x2, y2] = pt(r2, b), [x3, y3] = pt(r1, b), [x4, y4] = pt(r1, a);
    const large = b - a > 180 ? 1 : 0;
    return `M${f(x1)} ${f(y1)}A${r2} ${r2} 0 ${large} 1 ${f(x2)} ${f(y2)}L${f(x3)} ${f(y3)}A${r1} ${r1} 0 ${large} 0 ${f(x4)} ${f(y4)}Z`;
  }

  let uid = 0;
  /**
   * o: { key, cat, tiers:[...], reached: number of tiers reached (0 = not reached),
   *      value: "1.000" (centre text), year: "2022" (ring text), size: px }
   */
  function badge(o) {
    const id = "b" + (++uid);
    const earned = o.reached > 0;
    const base = CAT_COLOR[o.cat] || "#555";
    const deep = shade(base, 0.28);
    const tint = mix(base, 0.9);
    const size = o.size || 112;
    const glyph = GLYPH[o.key] || "";
    const n = o.tiers.length;

    // tier slices across the top 150 degrees of the ring
    const span = n === 1 ? 26 : Math.min(150, 26 * n);
    const gap = n > 6 ? 3 : 5;
    const segW = (span - gap * (n - 1)) / n;
    let slices = "";
    for (let i = 0; i < n; i++) {
      const a = -span / 2 + i * (segW + gap);
      const on = i < o.reached;
      const attrs = earned
        ? (on ? 'fill="#fff" fill-opacity=".95"' : 'fill="#fff" fill-opacity=".2"')
        : (on ? 'fill="currentColor" fill-opacity=".5"' : 'fill="none" stroke="currentColor" stroke-opacity=".35" stroke-width=".6"');
      slices += `<path d="${band(47, 53.6, a, a + segW)}" ${attrs}/>`;
    }

    // year along the bottom of the ring (path runs left to right under the centre)
    const [lx, ly] = pt(49.5, 235), [rx, ry] = pt(49.5, 125);
    const yearPath = `M${f(lx)} ${f(ly)}A49.5 49.5 0 0 0 ${f(rx)} ${f(ry)}`;

    const ring = earned
      ? `<circle cx="60" cy="61.6" r="57" fill="#000" fill-opacity=".14"/>
         <circle cx="60" cy="60" r="57" fill="url(#${id}g)"/>
         <path d="${rosette(50.2, 2.1, 30, 0)}" fill="none" stroke="#fff" stroke-opacity=".28" stroke-width=".55"/>
         <path d="${rosette(50.2, 2.1, 30, Math.PI)}" fill="none" stroke="#fff" stroke-opacity=".28" stroke-width=".55"/>
         <circle cx="60" cy="60" r="56" fill="none" stroke="#fff" stroke-opacity=".35" stroke-width=".8"/>
         <circle cx="60" cy="60" r="44.6" fill="none" stroke="#fff" stroke-opacity=".55" stroke-width="1"/>
         <circle cx="60" cy="60" r="43" fill="url(#${id}f)"/>
         <circle cx="60" cy="60" r="42.2" fill="none" stroke="${deep}" stroke-opacity=".18" stroke-width="1.4"/>
         <circle cx="60" cy="60" r="38.5" fill="none" stroke="${base}" stroke-opacity=".28" stroke-width=".7" stroke-dasharray="1.2 2.2"/>`
      : `<circle cx="60" cy="60" r="56.5" fill="none" stroke="currentColor" stroke-opacity=".35" stroke-width="1"/>
         <circle cx="60" cy="60" r="44" fill="none" stroke="currentColor" stroke-opacity=".35" stroke-width="1" stroke-dasharray="2 3"/>`;

    return `<svg class="ms-badge${earned ? "" : " is-off"}" viewBox="0 0 120 120" width="${size}" height="${size}" aria-hidden="true" focusable="false">
      <defs>
        <radialGradient id="${id}g" cx="35%" cy="28%" r="80%"><stop offset="0" stop-color="${mix(base, 0.18)}"/><stop offset=".55" stop-color="${base}"/><stop offset="1" stop-color="${deep}"/></radialGradient>
        <radialGradient id="${id}f" cx="40%" cy="30%" r="75%"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="${tint}"/></radialGradient>
        <path id="${id}y" d="${yearPath}"/>
      </defs>
      ${ring}
      ${slices}
      ${earned && o.year ? `<text font-family="Segoe UI Variable Text, Segoe UI, system-ui, sans-serif" font-size="8.6" font-weight="700" letter-spacing="2" fill="#fff" fill-opacity=".92"><textPath href="#${id}y" startOffset="50%" text-anchor="middle">${o.year}</textPath></text>` : ""}
      <g transform="translate(${earned ? 41 : 41} ${o.value ? 25 : 32}) scale(1.58)" fill="none" stroke="${earned ? deep : "currentColor"}" stroke-opacity="${earned ? 1 : 0.45}" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" color="${earned ? deep : "currentColor"}">${glyph}</g>
      ${o.value ? `<text x="60" y="${earned ? 83 : 83}" text-anchor="middle" font-family="Segoe UI Variable Display, Segoe UI, system-ui, sans-serif" font-size="14" font-weight="700" fill="${earned ? deep : "currentColor"}" fill-opacity="${earned ? 1 : 0.45}">${o.value}</text>` : ""}
    </svg>`;
  }

  window.MilestoneBadge = { badge, CAT_COLOR, GLYPH };
})();
