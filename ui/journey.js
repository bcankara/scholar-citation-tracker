"use strict";
/* The Journey page: a pen-and-ink map drawn straight on the page background.

   The terrain is the static drawing ui/journey/map.svg (made by tools/gen_journey_map.py). This file
   adds what depends on the person's numbers: the travelled part of the route re-inked in the accent
   colour, a mark on every waypoint, the current position, the yearly goal pennants, and the zoom and
   pan of the map. Waypoint n sits at a fixed fraction of the route (data-wp on #jr-route); a total
   between two waypoints is placed by linear interpolation of the citations between them. */
(() => {
  // Waypoints in citations. A total above the last one is shown as "10000+" at the last waypoint.
  const WAYPOINTS = [1, 5, 10, 25, 50, 75, 100, 150, 200, 250, 300, 400, 500, 750, 1000, 1500, 2000, 3000, 4000, 5000, 7500, 10000];
  const SVGNS = "http://www.w3.org/2000/svg";
  const Z_MAX = 1.6;
  const Z_STEP = 1.3;
  const FAR_BELOW = 0.5; // below this zoom the small labels are hidden
  // the sea crossings: between the last waypoint of one island and the first of the next (indexes in WAYPOINTS):
  // 100 -> 150, 1000 -> 1500 and 5000 -> 7500. The ship sails there.
  const SEA_SPANS = [[6, 7], [14, 15], [19, 20]];
  const MAJOR = new Set([1, 100, 500, 1000, 5000, 10000]); // keep their number on the overview

  const $ = (selector, root = document) => root.querySelector(selector);
  const clamp = (value, low, high) => Math.min(high, Math.max(low, value));
  function el(tag, attrs = {}, text) {
    const node = document.createElementNS(SVGNS, tag);
    for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function create({ invoke, t, number, formatDate, lang, scope, isOpen, onError }) {
    const page = $("#page-journey");
    const scroller = $("#journeyScroll");
    const canvas = $("#journeyCanvas");
    const line = $("#journeyLine");
    const form = $("#journeyGoals");
    const message = $("#jrGoalMsg");
    const modeButton = $("#jrZoomMode");
    const modeText = $("#jrZoomModeText");
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");

    let model = null;
    let scopeKey = null;
    let request = 0;
    let svg = null, route = null, routeLength = 0, fractions = null, dyn = null, inkGroup = null;
    let width = 0, height = 0, isles = [], bounds = null;
    let zoom = 0, zoomNear = 1, zoomFar = 0.2, userZoomed = false;
    let marker = null; // {x, y} of the current position, in map units
    let drawn = false; // the ink was drawn once since the page was opened
    let busy = null;
    let loading = null;
    const seenNow = new Set(); // waypoints acknowledged in this session

    // ------------------------------------------------------------ the drawing
    function ensureMap() {
      if (!loading) {
        loading = fetch("journey/map.svg").then((r) => {
          if (!r.ok) throw new Error("map.svg " + r.status);
          return r.text();
        }).then((text) => {
          canvas.innerHTML = text;
          svg = $("#jr-svg", canvas);
          route = $("#jr-route", svg);
          dyn = $("#jr-dyn", svg);
          inkGroup = $("#jr-route-g", svg);
          width = Number(svg.dataset.w);
          height = Number(svg.dataset.h);
          fractions = route.dataset.wp.split(",").map(Number);
          isles = (svg.dataset.isles || "").split("|").filter(Boolean).map((q) => q.split(",").map(Number));
          routeLength = route.getTotalLength();
          // the ink: the route again in the accent colour, uncovered by a mask that grows along it
          const mask = el("mask", { id: "jr-mk", maskUnits: "userSpaceOnUse", x: 0, y: 0, width, height });
          mask.append(el("path", { id: "jr-mk-path", d: route.getAttribute("d"), pathLength: 1000, class: "mk" }));
          $("defs", svg).append(mask);
          inkGroup.insertBefore(el("path", { d: route.getAttribute("d"), class: "halo" }), route);
          inkGroup.append(el("path", { id: "jr-ink", d: route.getAttribute("d"), class: "ink", mask: "url(#jr-mk)" }));
          measure();
          setZoom(zoomNear, null);
        }).catch((error) => { loading = null; onError(error); });
      }
      return loading;
    }

    let labelBoxes = [];
    function measureLabels() {
      labelBoxes = [];
      for (const node of svg.querySelectorAll("text.cap")) {
        let b;
        try { b = node.getBBox(); } catch (error) { continue; }
        if (!b.width) continue;
        labelBoxes.push({ x0: b.x - 4, y0: b.y - 3, x1: b.x + b.width + 4, y1: b.y + b.height + 3, cx: b.x + b.width / 2, cy: b.y + b.height / 2, small: node.classList.contains("sm") });
      }
    }

    function labels() {
      if (!svg) return;
      const upper = lang();
      for (const node of svg.querySelectorAll("[data-jl]")) {
        const text = t("jr.l_" + node.dataset.jl);
        node.textContent = node.dataset.up ? text.toLocaleUpperCase(upper) : text;
      }
      measureLabels();
    }

    // ------------------------------------------------------------ positions on the route
    /** Fraction of the route reached with `value` citations (linear between two waypoints). */
    function fractionAt(value) {
      if (!fractions || value <= WAYPOINTS[0]) return 0;
      const last = WAYPOINTS.length - 1;
      if (value >= WAYPOINTS[last]) return fractions[last];
      let k = 0;
      while (WAYPOINTS[k + 1] <= value) k++;
      return fractions[k] + (fractions[k + 1] - fractions[k]) * (value - WAYPOINTS[k]) / (WAYPOINTS[k + 1] - WAYPOINTS[k]);
    }

    function pointAt(fraction) {
      const d = fraction * routeLength;
      const p = route.getPointAtLength(d);
      const a = route.getPointAtLength(Math.max(0, d - 3));
      const b = route.getPointAtLength(Math.min(routeLength, d + 3));
      const len = Math.hypot(b.x - a.x, b.y - a.y) || 1;
      return { x: p.x, y: p.y, tx: (b.x - a.x) / len, ty: (b.y - a.y) / len };
    }

    /** Unit normal on the upper side of the route (or the lower one when `below`). */
    function normal(p, below = false) {
      let nx = -p.ty, ny = p.tx;
      if ((ny > 0) !== below) { nx = -nx; ny = -ny; }
      return { nx, ny };
    }

    // ------------------------------------------------------------ marks
    const f1 = (v) => v.toFixed(1);

    function waypointMark(k, p, state, title) {
      const { x, y } = p;
      const { nx, ny } = normal(p);
      const group = el("g", { class: "wm " + state, style: `--at:${f1(fractions[k] * 100)}` });
      group.append(el("circle", { cx: f1(x), cy: f1(y), r: 11, class: "hit" }));
      const ring = `M${f1(x - 5)} ${f1(y)} C${f1(x - 5)} ${f1(y - 5)} ${f1(x + 4)} ${f1(y - 6)} ${f1(x + 5)} ${f1(y)} C${f1(x + 5)} ${f1(y + 5)} ${f1(x - 4)} ${f1(y + 6)} ${f1(x - 5)} ${f1(y + 1)}`;
      const major = MAJOR.has(WAYPOINTS[k]) ? " keep" : "";
      const label = WAYPOINTS[k] === WAYPOINTS[WAYPOINTS.length - 1] && model.total > WAYPOINTS[WAYPOINTS.length - 1]
        ? number(WAYPOINTS[k]) + "+" : number(WAYPOINTS[k]);
      if (state === "next") {
        group.append(el("path", { d: `M${f1(x - 12)} ${f1(y - 1)} C${f1(x - 11)} ${f1(y - 11)} ${f1(x + 9)} ${f1(y - 13)} ${f1(x + 12)} ${f1(y - 1)} C${f1(x + 13)} ${f1(y + 10)} ${f1(x - 8)} ${f1(y + 12)} ${f1(x - 11)} ${f1(y + 2)}`, class: "nxt" }));
        group.append(el("path", { d: `M${f1(x - 8)} ${f1(y - 8)} C${f1(x - 3)} ${f1(y - 13)} ${f1(x + 7)} ${f1(y - 11)} ${f1(x + 10)} ${f1(y - 5)}`, class: "nxt thin" }));
        group.append(el("circle", { cx: f1(x), cy: f1(y), r: 2.6, class: "nxt-d" }));
        group.append(el("text", { x: f1(x + nx * 28), y: f1(y + ny * 28 + 7), "text-anchor": "middle", class: "wn nx keep" }, label));
        return group;
      }
      if (state === "done") {
        group.append(el("path", { d: ring, class: "wc done" }));
        group.append(el("path", { d: `M${f1(x - 2.5)} ${f1(y - 2.5)} l5 5 M${f1(x + 2.5)} ${f1(y - 2.5)} l-5 5`, class: "wc done" }));
      } else {
        group.append(el("path", { d: ring, class: "wc" }));
        group.append(el("path", { d: `M${f1(x - 2.5)} ${f1(y)} l5 0 M${f1(x)} ${f1(y - 2.5)} l0 5`, class: "wc fut" }));
      }
      group.append(el("text", { x: f1(x + nx * 19), y: f1(y + ny * 19 + 5), "text-anchor": "middle", class: "wn" + (state === "done" ? " dn" : "") + major }, label));
      return group;
    }

    // ------------------------------------------------------------ the pin (or ship), its note and the goal pennant
    const textWidth = (str, px) => str.length * px * 0.56;
    const hit = (a, b) => a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1;
    const overlap = (box, others) => others.reduce((n, o) => n + (hit(box, o) ? 1 : 0), 0);
    const onSea = (total) => SEA_SPANS.some(([from, to]) => total > WAYPOINTS[from] && total < WAYPOINTS[to]);

    /** The goal in citations the helm shows now (the draft while it is turned, else the saved one). */
    const goalNow = () => (wheels.target ? draft.target : model && model.goal_target ? model.goal_target : 0);

    /** Builds the current mark and the goal pennant, placing the labels so that nothing overlaps. */
    function liveMarks(total) {
      const shown = Math.min(total, WAYPOINTS[WAYPOINTS.length - 1]);
      const p = pointAt(fractionAt(shown));
      marker = { x: p.x, y: p.y };
      const sea = onSea(total);
      const used = [sea ? { x0: p.x - 26, y0: p.y - 52, x1: p.x + 26, y1: p.y + 8 } : { x0: p.x - 11, y0: p.y - 42, x1: p.x + 11, y1: p.y }];
      // the waypoint numbers near the marker are obstacles too (their size follows the zoom)
      const tb = clamp(0.75 / zoom, 1, 2.2), tbw = clamp(12 / (15.5 * zoom), 1, 5);
      const nextK = nextIndex(total);
      WAYPOINTS.forEach((n, k) => {
        const q = pointAt(fractions[k]);
        if (Math.hypot(q.x - p.x, q.y - p.y) > 160 * tb) return;
        const big = k === nextK, keep = big || MAJOR.has(n);
        if (zoom < FAR_BELOW && !keep) return;
        const fs = (big ? 20 : 15.5) * (keep ? tbw : tb), off = (big ? 28 : 19) * (keep ? Math.max(tbw, 1) : 1);
        const { nx, ny } = normal(q);
        const lx = q.x + nx * off, ly = q.y + ny * off + (big ? 7 : 5), lw = textWidth(number(n), fs) / 2 + 6;
        used.push({ x0: lx - lw, y0: ly - fs, x1: lx + lw, y1: ly + 6 });
      });
      // the names drawn on the map are obstacles too (settlements, regions; the small ones are hidden when zoomed out)
      for (const lb of labelBoxes) {
        if (zoom < FAR_BELOW && lb.small) continue;
        if (Math.hypot(lb.cx - p.x, lb.cy - p.y) < 260 * tb) used.push(lb);
      }
      let pens = null;
      const goal = goalNow();
      let flagRect = null;
      if (model.year_start !== null && goal) {
        const value = model.year_start + goal;
        const gp = pointAt(fractionAt(value));
        const text = t("jr.flag_target", { year: model.year, n: number(goal) });
        const w = textWidth(text, 14) + 48;
        // the pennant always stands upright (pole vertical, flag on top, flying left or right); when the
        // spot is taken the pole gets taller, the pennant is never turned
        const tries = [];
        for (const rise of [62, 96, 130]) for (const dir of [1, -1]) {
          const top = gp.y - rise;
          const x0 = dir > 0 ? gp.x - 3 : gp.x - w, x1 = dir > 0 ? gp.x + w : gp.x + 3;
          tries.push({ dir, top, rise, boxes: [{ x0: gp.x - 3, y0: top - 3, x1: gp.x + 3, y1: gp.y }, { x0, y0: top - 2, x1, y1: top + 24 }] });
        }
        tries.sort((u, v) => overlap(u.boxes[0], used) + overlap(u.boxes[1], used) - overlap(v.boxes[0], used) - overlap(v.boxes[1], used) || u.rise - v.rise);
        const o = tries[0];
        const done = total >= value;
        const g = el("g", { class: "pen" + (done ? " done" : "") });
        const d = o.dir, top = o.top;
        g.append(el("path", { d: `M${f1(gp.x)} ${f1(gp.y)} L${f1(gp.x)} ${f1(top - 3)}`, class: "ln pole" }));
        g.append(el("circle", { cx: f1(gp.x), cy: f1(gp.y), r: 2.6, class: "pole-foot" }));
        g.append(el("path", { d: `M${f1(gp.x)} ${f1(top)} Q${f1(gp.x + 20 * d)} ${f1(top + 3)} ${f1(gp.x + 38 * d)} ${f1(top + 10)} Q${f1(gp.x + 20 * d)} ${f1(top + 17)} ${f1(gp.x)} ${f1(top + 20)} Z`, class: "flag" }));
        g.append(el("text", { x: f1(gp.x + 44 * d), y: f1(top + 15), class: "fl-t", "text-anchor": d > 0 ? "start" : "end" }, text));
        pens = el("g", { class: "pens" });
        pens.append(g);
        used.push(o.boxes[0], o.boxes[1]);
        flagRect = { x: gp.x, y: gp.y, box: o.boxes[1] };
      }
      // the pin or ship
      const { x, y } = p;
      const cur = el("g", { class: "cur" });
      if (sea) {
        const dir = p.tx < 0 ? -1 : 1;
        const tilt = clamp(Math.atan2(p.ty * dir, Math.abs(p.tx)) * 180 / Math.PI, -14, 14);
        const ship = el("g", { class: "ship", transform: `translate(${f1(x)} ${f1(y + 3)}) rotate(${f1(tilt * dir)}) scale(${0.78 * dir} 0.78)` });
        ship.append(el("path", { d: "M-26 0 Q0 14 30 -2 L24 -8 L-20 -8 Z", class: "ship-hull" }));
        ship.append(el("path", { d: "M0 -8 L0 -52 M0 -50 L20 -12 L0 -12 M-1 -44 L-16 -14 L-1 -14", class: "ship-sail" }));
        ship.append(el("path", { d: "M0 -52 l10 3 l-10 3", class: "ship-flag" }));
        cur.append(ship);
      } else {
        cur.append(el("path", { d: `M${f1(x)} ${f1(y)} C${f1(x - 4)} ${f1(y - 8)} ${f1(x - 9)} ${f1(y - 13)} ${f1(x - 9)} ${f1(y - 19)} A9 9 0 1 1 ${f1(x + 9)} ${f1(y - 19)} C${f1(x + 9)} ${f1(y - 13)} ${f1(x + 4)} ${f1(y - 8)} ${f1(x)} ${f1(y)} Z`, class: "pin" }));
        cur.append(el("circle", { cx: f1(x), cy: f1(y - 19), r: 3.4, class: "pin-d" }));
      }
      // the note: above right, above left, below right, below left; the first spot that is free
      const text = total > WAYPOINTS[WAYPOINTS.length - 1] ? t("jr.note_over", { n: number(WAYPOINTS[WAYPOINTS.length - 1]) })
        : t(total === 1 ? "jr.note_one" : "jr.note", { n: number(total) });
      const w = textWidth(text, 16 * tb) + 6;
      const up = sea ? y - 54 * tb : y - 30 * tb, down = y + 28 * tb;
      const spots = [[x + 16 * tb, up, 1], [x - 16 * tb, up, -1], [x + 16 * tb, down, 1], [x - 16 * tb, down, -1], [x + 16 * tb, up - 26 * tb, 1], [x - 16 * tb, up - 26 * tb, -1]].map(([tx, ty, dir]) => ({ tx, ty, dir, box: { x0: dir > 0 ? tx : tx - w, y0: ty - 16 * tb, x1: dir > 0 ? tx + w : tx, y1: ty + 4 } }));
      spots.sort((u, v) => overlap(u.box, used) - overlap(v.box, used));
      const best = spots[0];
      cur.append(el("text", { x: f1(best.tx), y: f1(best.ty), class: "note keep", "text-anchor": best.dir > 0 ? "start" : "end" }, text));
      return { pens, cur, flagRect };
    }

    /** Replaces the pin, note and pennant (the helm is being turned); keeps the pennant in view. */
    function refreshLive(follow) {
      if (!svg || !model || model.total === null || !drawn) return;
      const old = { pens: $(".pens", dyn), cur: $(".cur", dyn) };
      svg.classList.remove("inking");
      const live = liveMarks(model.total);
      if (old.pens) old.pens.remove();
      if (old.cur) old.cur.remove();
      if (live.pens) dyn.append(live.pens);
      dyn.append(live.cur);
      if (follow && live.flagRect) keepInView(live.flagRect);
    }

    /** Pans gently so that the pennant stays on screen. */
    function keepInView(r) {
      const m = 70;
      const x0 = Math.min(r.x, r.box.x0) * zoom - scroller.scrollLeft, x1 = Math.max(r.x, r.box.x1) * zoom - scroller.scrollLeft;
      const y0 = Math.min(r.y, r.box.y0) * zoom - scroller.scrollTop, y1 = Math.max(r.y, r.box.y1) * zoom - scroller.scrollTop;
      if (x0 >= m && x1 <= scroller.clientWidth - m && y0 >= m && y1 <= scroller.clientHeight - m) return;
      scroller.scrollTo({ left: r.x * zoom - scroller.clientWidth / 2, top: r.y * zoom - scroller.clientHeight / 2, behavior: reduced.matches ? "auto" : "smooth" });
    }

    // ------------------------------------------------------------ draw
    function nextIndex(total) {
      return WAYPOINTS.findIndex((n) => n > total);
    }

    function reachedDate(threshold) {
      const row = model.unlocks.find((u) => u.threshold === threshold);
      return row && row.observed_at ? formatDate(row.observed_at) : "";
    }

    // ------------------------------------------------------------ waypoint note cards
    const card = $("#jrWpCard");
    let cardK = null, cardPinned = false, cardTimer = null;
    const reachedIso = (n) => { const row = model.unlocks.find((u) => u.threshold === n); return row && row.observed_at ? row.observed_at : ""; };

    function cardContent(k) {
      const n = WAYPOINTS[k], total = model.total;
      const title = document.createElement("div");
      title.className = "wp-t";
      title.textContent = t(n === 1 ? "jr.note_one" : "jr.note", { n: number(n) });
      const out = [title];
      const add = (cls, text) => { const d = document.createElement("div"); d.className = cls; d.textContent = text; out.push(d); };
      if (total !== null && total >= n) {
        const iso = reachedIso(n);
        add("wp-d", iso ? formatDate(iso) : t("jr.wp_date_unknown"));
        const prev = k > 0 ? reachedIso(WAYPOINTS[k - 1]) : "";
        if (iso && prev) {
          const days = Math.round((new Date(iso) - new Date(prev)) / 86400000);
          add("wp-k", days <= 0 ? t("jr.wp_took_same") : days === 1 ? t("jr.wp_took_one") : t("jr.wp_took", { n: number(days) }));
        }
        add("wp-n", t("jr.wp_note_" + n));
      } else {
        title.textContent = t("jr.wp_ahead", { n: number(n), left: number(n - (total || 0)) });
      }
      return out;
    }

    function placeCard(k) {
      const p = pointAt(fractions[k]);
      const x = p.x * zoom - scroller.scrollLeft, y = p.y * zoom - scroller.scrollTop;
      const cw = scroller.clientWidth, ch = scroller.clientHeight;
      const w = card.offsetWidth, h = card.offsetHeight;
      let left = clamp(x + 14, 8, Math.max(8, cw - w - 8));
      let top = y - h - 16;
      if (top < 8) top = Math.min(y + 22, Math.max(8, ch - h - 8));
      card.style.left = left + "px";
      card.style.top = top + "px";
    }

    function showCard(k, auto) {
      if (!model) return;
      clearTimeout(cardTimer);
      card.replaceChildren(...cardContent(k));
      card.hidden = false;
      cardK = k;
      placeCard(k);
      if (auto) cardTimer = setTimeout(() => { if (!cardPinned) hideCard(); }, 6500);
    }

    function hideCard() {
      clearTimeout(cardTimer);
      card.hidden = true;
      cardK = null;
      cardPinned = false;
      for (const g of dyn ? dyn.querySelectorAll(".wm.on") : []) g.classList.remove("on");
    }

    function wireMark(group, k, label) {
      group.setAttribute("tabindex", zoom >= FAR_BELOW ? "0" : "-1");
      group.setAttribute("role", "button");
      group.setAttribute("aria-label", label);
      group.addEventListener("pointerenter", () => { if (!cardPinned) showCard(k, false); });
      group.addEventListener("pointerleave", () => { if (!cardPinned) hideCard(); });
      group.addEventListener("focus", () => { if (!cardPinned) showCard(k, false); });
      group.addEventListener("blur", () => { if (!cardPinned) hideCard(); });
      const toggle = () => {
        if (cardK === k && cardPinned) { hideCard(); return; }
        hideCard();
        cardPinned = true;
        group.classList.add("on");
        showCard(k, false);
      };
      group.addEventListener("click", toggle);
      group.addEventListener("keydown", (event) => { if (event.key === "Enter" || event.key === " ") { event.preventDefault(); toggle(); } });
    }
    document.addEventListener("keydown", (event) => { if (event.key === "Escape" && !card.hidden) { hideCard(); } });
    document.addEventListener("pointerdown", (event) => { if (!card.hidden && !event.target.closest(".wm")) hideCard(); });
    scroller.addEventListener("scroll", () => { if (!card.hidden && cardK !== null) placeCard(cardK); });

    function draw(animateFrom) {
      if (!svg || !model) return;
      labels();
      dyn.replaceChildren();
      const ink = $("#jr-ink", svg);
      const maskPath = $("#jr-mk-path", svg);
      for (const a of maskPath.getAnimations()) a.cancel();
      if (model.total === null) {
        ink.style.visibility = "hidden";
        marker = null;
        return;
      }
      ink.style.visibility = "";
      const total = model.total;
      const to = fractionAt(total) * 1000;
      // the ink grows from `animateFrom` (a fraction of 1000) to the current place
      const start = animateFrom === null || reduced.matches ? to : animateFrom;
      const next = nextIndex(total);
      const marks = el("g", { class: "marks" });
      WAYPOINTS.forEach((n, k) => {
        const p = pointAt(fractions[k]);
        const state = n <= total ? "done" : k === next ? "next" : "future";
        const date = state === "done" ? reachedDate(n) : "";
        const title = state === "done"
          ? (date ? t("jr.stop_reached", { n: number(n), date }) : t("jr.stop_reached_nodate", { n: number(n) }))
          : t("jr.stop_ahead", { n: number(n) });
        const mark = waypointMark(k, p, state, title);
        wireMark(mark, k, state === "done" ? title : t("jr.wp_ahead", { n: number(n), left: number(n - total) }));
        if (fractions[k] * 1000 <= start) mark.classList.add("old"); // already inked: no entrance
        marks.append(mark);
      });
      dyn.append(marks);
      const live = liveMarks(total);
      if (live.pens) dyn.append(live.pens);
      dyn.append(live.cur);
      if (next >= 0) {
        const p = pointAt(fractions[next]);
        dyn.insertBefore(el("circle", { cx: f1(p.x), cy: f1(p.y), r: 14, class: "pulse" }), marks);
      }
      maskPath.style.strokeDasharray = `${to} 1000`;
      svg.classList.toggle("inking", start < to);
      if (start < to) {
        const duration = clamp(900 + (to - start) * 3, 900, 2600);
        maskPath.animate([{ strokeDasharray: `${start} 1000` }, { strokeDasharray: `${to} 1000` }],
          { duration, easing: "cubic-bezier(.4,.1,.2,1)", fill: "both" });
        svg.style.setProperty("--ink-ms", duration + "ms");
        svg.style.setProperty("--ink-from", (start / 10).toFixed(2));
        svg.style.setProperty("--ink-to", (to / 10).toFixed(2));
      }
    }

    // ------------------------------------------------------------ the line and the goals form
    const strong = (text) => ({ strong: text });
    function fragment(key, vars) {
      const out = document.createDocumentFragment();
      const text = t(key, Object.fromEntries(Object.entries(vars).map(([k, v]) => [k, `\u0001${k}\u0002`])));
      for (const part of text.split(/(\u0001\w+\u0002)/)) {
        const m = /^\u0001(\w+)\u0002$/.exec(part);
        const value = m ? vars[m[1]] : part;
        if (value && value.strong !== undefined) {
          const b = document.createElement("b");
          b.textContent = value.strong;
          out.append(b);
        } else if (value) out.append(value);
      }
      return out;
    }

    function renderLine() {
      line.replaceChildren();
      const row = (node) => { const p = document.createElement("p"); p.append(node); line.append(p); };
      if (!model || model.total === null) { row(document.createTextNode(t("jr.line_wait"))); return; }
      const total = model.total;
      const last = WAYPOINTS[WAYPOINTS.length - 1];
      row(fragment(total > last ? "jr.line_total_over" : total === 1 ? "jr.line_total_one" : "jr.line_total", { n: strong(number(total > last ? last : total)) }));
      const next = nextIndex(total);
      row(next >= 0
        ? fragment("jr.line_next", { stop: strong(number(WAYPOINTS[next])), left: number(WAYPOINTS[next] - total) })
        : document.createTextNode(t("jr.line_last")));
      if (model.year_gain !== null) {
        const year = document.createDocumentFragment();
        year.append(fragment("jr.line_year", { year: String(model.year), gain: strong(number(model.year_gain)) }));
        if (model.goal_target) year.append(" / ", fragment("jr.line_target", { n: strong(number(model.goal_target)) }));
        row(year);
      }
    }

    // the notebook: a small note page with the essentials
    const logBtn = $("#jrLogBtn"), logPop = $("#jrLog");
    function setLog(open, back) {
      logPop.hidden = !open;
      logBtn.setAttribute("aria-expanded", open ? "true" : "false");
      if (open) logPop.focus();
      else if (back) logBtn.focus();
    }
    logBtn.addEventListener("click", () => setLog(logPop.hidden, true));
    document.addEventListener("pointerdown", (event) => { if (!logPop.hidden && !logPop.contains(event.target) && !logBtn.contains(event.target)) setLog(false, false); });
    logPop.addEventListener("keydown", (event) => { if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); setLog(false, true); } });
    logBtn.addEventListener("keydown", (event) => { if (event.key === "Escape" && !logPop.hidden) { event.preventDefault(); setLog(false, true); } });

    // ------------------------------------------------------------ the helm: two steering wheels set the year's goals
    const GOAL_MAX = 100000;
    const DEG_PER_UNIT = 10; // a wheel turns this far for one citation
    const draft = { target: 0 };
    let saved = { target: 0 };
    let formYear = null;
    const wheels = {};

    function wheelSvg() {
      let spokes = "";
      for (let i = 0; i < 8; i++) {
        spokes += `<g transform="rotate(${i * 45})"><path d="M0 -9 L0 -43" class="hw-spoke"/><circle cy="-47" r="${i === 0 ? 4.2 : 3.2}" class="${i === 0 ? "hw-top" : "hw-knob"}"/></g>`;
      }
      return `<svg viewBox="-60 -60 120 120" width="112" height="112" aria-hidden="true" focusable="false">
        <path class="hw-pointer" d="M0 -56 l5.5 9 h-11 Z"/>
        <g class="hw-rot"><circle r="38" class="hw-ring"/><circle r="33" class="hw-ring thin"/>${spokes}<circle r="10" class="hw-hub"/><circle r="3" class="hw-dot"/></g></svg>`;
    }

    function buildWheel(slot, kind) {
      slot.innerHTML = `<div class="helm" role="spinbutton" tabindex="0" aria-describedby="helmTip" aria-valuemin="0" aria-valuemax="${GOAL_MAX}">${wheelSvg()}</div><div class="helm-txt"><div class="helm-label"></div><div class="helm-val"></div><input class="helm-edit input" type="number" min="0" max="${GOAL_MAX}" step="1" hidden></div>`;
      const w = { kind, slot, label: $(".helm-label", slot), body: $(".helm", slot), rot: $(".hw-rot", slot), val: $(".helm-val", slot), edit: $(".helm-edit", slot) };
      wheels[kind] = w;
      const apply = (value) => { draft[kind] = clamp(Math.round(value), 0, GOAL_MAX); paintWheels(); refreshLive(true); scheduleSave(); };
      const step = (n) => apply(draft[kind] + n);
      w.body.addEventListener("keydown", (event) => {
        const keys = { ArrowUp: 1, ArrowRight: 1, ArrowDown: -1, ArrowLeft: -1, PageUp: 10, PageDown: -10 };
        if (event.key in keys) { event.preventDefault(); step(keys[event.key]); }
        else if (event.key === "Home") { event.preventDefault(); apply(0); }
        else if (event.key === "End") { event.preventDefault(); apply(GOAL_MAX); }
        else if (event.key === "Enter" || event.key === "F2") { event.preventDefault(); openEdit(w); }
      });
      w.body.addEventListener("wheel", (event) => {
        event.preventDefault();
        step((event.deltaY < 0 ? 1 : -1) * (event.shiftKey ? 10 : 1));
      }, { passive: false });
      // dragging round the hub turns the wheel: DEG_PER_UNIT degrees per citation, faster when spun fast
      let drag = null;
      const angleOf = (event) => {
        const r = w.body.getBoundingClientRect();
        return Math.atan2(event.clientY - (r.top + r.height / 2), event.clientX - (r.left + r.width / 2)) * 180 / Math.PI;
      };
      w.body.addEventListener("pointerdown", (event) => {
        if (event.button !== 0) return;
        drag = { id: event.pointerId, last: angleOf(event), acc: 0 };
        w.body.setPointerCapture(event.pointerId);
        w.body.classList.add("turning");
        w.body.focus();
      });
      w.body.addEventListener("pointermove", (event) => {
        if (!drag || event.pointerId !== drag.id) return;
        const now = angleOf(event);
        let delta = now - drag.last;
        if (delta > 180) delta -= 360; else if (delta < -180) delta += 360;
        drag.last = now;
        drag.acc += delta;
        let units = Math.trunc(drag.acc / DEG_PER_UNIT);
        if (!units) return;
        drag.acc -= units * DEG_PER_UNIT;
        if (Math.abs(units) >= 3) units *= 4;
        step(units);
      });
      const endDrag = (event) => { if (drag && event.pointerId === drag.id) { drag = null; w.body.classList.remove("turning"); } };
      w.body.addEventListener("pointerup", endDrag);
      w.body.addEventListener("pointercancel", endDrag);
      w.body.addEventListener("dblclick", () => openEdit(w));
      w.val.addEventListener("dblclick", () => openEdit(w));
      w.edit.addEventListener("keydown", (event) => {
        if (event.key === "Enter") { event.preventDefault(); closeEdit(w, true); }
        else if (event.key === "Escape") { event.preventDefault(); closeEdit(w, false); }
      });
      w.edit.addEventListener("blur", () => closeEdit(w, true));
      w.body.addEventListener("blur", () => flushSave());
    }

    function openEdit(w) {
      w.edit.hidden = false;
      w.val.hidden = true;
      w.edit.value = draft[w.kind] || "";
      w.edit.setAttribute("aria-label", t("jr.helm_edit"));
      w.edit.focus();
      w.edit.select();
    }

    function closeEdit(w, commit) {
      if (w.edit.hidden) return;
      const raw = w.edit.value.trim();
      w.edit.hidden = true;
      w.val.hidden = false;
      if (commit) {
        const n = raw === "" ? 0 : Number(raw);
        if (Number.isInteger(n) && n >= 0 && n <= GOAL_MAX) { draft[w.kind] = n; scheduleSave(); }
        else { draft[w.kind] = saved[w.kind]; say("jr.goals_err_range", {}, true); }
      }
      paintWheels();
      refreshLive(true);
      w.body.focus();
    }

    function paintWheels() {
      const year = model ? model.year : new Date().getFullYear();
      for (const kind of ["target"]) {
        const w = wheels[kind];
        if (!w) continue;
        const value = draft[kind];
        const name = t("jr.goal_target");
        w.label.textContent = name;
        w.rot.style.transform = `rotate(${(value * DEG_PER_UNIT) % 360}deg)`;
        w.val.textContent = value ? number(value) : t("jr.helm_none");
        w.body.setAttribute("aria-label", `${name} · ${year}`);
        w.body.setAttribute("aria-valuenow", String(value));
        w.body.setAttribute("aria-valuetext", value ? t("jr.helm_value", { n: number(value) }) : t("jr.helm_none"));
      }
    }

    function say(key, vars, bad) {
      message.textContent = t(key, vars);
      message.classList.toggle("bad", !!bad);
      message.classList.add("show");
      clearTimeout(say.timer);
      say.timer = setTimeout(() => message.classList.remove("show"), bad ? 4500 : 2200);
    }

    function renderForm() {
      const year = model ? model.year : new Date().getFullYear();
      $("#jrGoalsTitle").textContent = t("jr.goals_title", { year });
      form.hidden = !model || model.total === null;
      if (!wheels.target) buildWheel($("#helmTarget"), "target");
      const fromModel = { target: model && model.goal_target ? model.goal_target : 0 };
      const clean = draft.target === saved.target;
      if (formYear !== year || clean) { formYear = year; Object.assign(draft, fromModel); }
      saved = fromModel;
      paintWheels();
    }

    // the goal is saved by itself: a short pause after the last turn, or when the helm loses focus
    let saveTimer = null;
    function scheduleSave() { clearTimeout(saveTimer); saveTimer = setTimeout(saveGoal, 700); }
    function flushSave() { if (saveTimer) { clearTimeout(saveTimer); saveTimer = null; saveGoal(); } }
    async function saveGoal() {
      saveTimer = null;
      const { target } = draft;
      if (!model || target === saved.target) return;
      try {
        await invoke("set_year_goal", { year: model.year, target });
        saved = { target };
        model.goal_target = target || null;
        say("jr.goals_saved");
        renderLine();
      } catch (error) {
        draft.target = saved.target;
        paintWheels();
        refreshLive(false);
        say("jr.goals_err_save", { error: String(error) }, true);
      }
    }

    // ------------------------------------------------------------ zoom and pan
    function measure() {
      const cw = scroller.clientWidth, ch = scroller.clientHeight;
      // the whole archipelago: the bounds of the islands with a little sea round them
      if (isles.length) {
        bounds = [Math.min(...isles.map((b) => b[0])) - 80, Math.min(...isles.map((b) => b[1])) - 90, Math.max(...isles.map((b) => b[2])) + 80, Math.max(...isles.map((b) => b[3])) + 90];
        zoomFar = Math.max(Math.min(cw / (bounds[2] - bounds[0]), ch / (bounds[3] - bounds[1])) * 0.99, 0.08);
      } else zoomFar = Math.max(Math.min(cw / width, ch / height), 0.08);
      // the island the pin is on (or the nearest one, at sea) with its neighbouring sea
      let fit = 0.75;
      if (marker && isles.length) {
        let best = isles[0], bd = Infinity;
        for (const b of isles) {
          const dx = Math.max(b[0] - marker.x, 0, marker.x - b[2]), dy = Math.max(b[1] - marker.y, 0, marker.y - b[3]);
          if (Math.hypot(dx, dy) < bd) { bd = Math.hypot(dx, dy); best = b; }
        }
        fit = Math.min(cw / ((best[2] - best[0]) * 1.2), ch / ((best[3] - best[1]) * 1.2));
      }
      zoomNear = clamp(fit, 0.5, 1.1);
      if (zoomNear < zoomFar * 1.25) zoomNear = Math.min(1.1, zoomFar * 1.25);
    }

    function applyScale() {
      svg.style.width = width * zoom + "px";
      svg.style.height = height * zoom + "px";
      // thin ink and small type stay readable when the whole map is in view
      const boost = clamp(Math.pow(0.8 / zoom, 0.9), 1, 3.2);
      svg.style.setProperty("--sb", boost.toFixed(2));
      svg.style.setProperty("--tb", clamp(0.75 / zoom, 1, 2.2).toFixed(2));
      svg.style.setProperty("--dash", `${(7 * boost).toFixed(2)} ${(5 * boost).toFixed(2)}`);
      page.classList.toggle("far", zoom < FAR_BELOW);
      modeText.textContent = t(zoom < (zoomNear + zoomFar) / 2 ? "jr.zoom_near" : "jr.zoom_all");
      // the main numbers stay about 12 px on screen even when the whole map is in view
      svg.style.setProperty("--tbw", clamp(12 / (15.5 * zoom), 1, 5).toFixed(2));
      if (dyn) for (const g of dyn.querySelectorAll(".wm")) g.setAttribute("tabindex", zoom >= FAR_BELOW ? "0" : "-1");
      if (!card.hidden) hideCard();
      if (drawn && model) refreshLive(false);
    }

    /** Sets the zoom; the map point under `anchor` ({x, y} in scroller pixels) stays where it is. */
    function setZoom(value, anchor) {
      if (!svg) return;
      const next = clamp(value, zoomFar, Z_MAX);
      const a = anchor || { x: scroller.clientWidth / 2, y: scroller.clientHeight / 2 };
      const ux = (scroller.scrollLeft + a.x) / zoom, uy = (scroller.scrollTop + a.y) / zoom;
      zoom = next;
      applyScale();
      if (anchor || !marker) {
        scroller.scrollLeft = ux * zoom - a.x;
        scroller.scrollTop = uy * zoom - a.y;
      } else center();
    }

    function center() {
      if (!marker) return;
      scroller.scrollLeft = marker.x * zoom - scroller.clientWidth / 2;
      scroller.scrollTop = marker.y * zoom - scroller.clientHeight / 2;
    }

    function resetView() {
      if (!svg) return;
      measure();
      userZoomed = false;
      zoom = zoomNear;
      applyScale();
      center();
    }

    function toggleMode() {
      if (!svg) return;
      measure();
      userZoomed = true;
      if (zoom < (zoomNear + zoomFar) / 2) { zoom = zoomNear; applyScale(); center(); userZoomed = false; }
      else {
        zoom = zoomFar; applyScale();
        const mx = bounds ? (bounds[0] + bounds[2]) / 2 : width / 2, my = bounds ? (bounds[1] + bounds[3]) / 2 : height / 2;
        scroller.scrollLeft = mx * zoom - scroller.clientWidth / 2;
        scroller.scrollTop = my * zoom - scroller.clientHeight / 2;
      }
    }

    function pointer(event) {
      const r = scroller.getBoundingClientRect();
      return { x: event.clientX - r.left, y: event.clientY - r.top };
    }

    // the wheel over the map zooms around the pointer (the page itself does not scroll); the map is moved by dragging
    scroller.addEventListener("wheel", (event) => {
      if (!svg) return;
      event.preventDefault();
      userZoomed = true;
      const unit = event.deltaMode === 1 ? 32 : event.deltaMode === 2 ? 400 : 1;
      setZoom(zoom * Math.exp(-event.deltaY * unit * 0.0018), pointer(event));
    }, { passive: false });

    let drag = null;
    scroller.addEventListener("pointerdown", (event) => {
      if (event.button !== 0 || event.pointerType === "touch" || event.target.closest(".wm")) return;
      drag = { x: event.clientX, y: event.clientY, left: scroller.scrollLeft, top: scroller.scrollTop, id: event.pointerId };
      scroller.setPointerCapture(event.pointerId);
      scroller.classList.add("dragging");
    });
    scroller.addEventListener("pointermove", (event) => {
      if (!drag || event.pointerId !== drag.id) return;
      scroller.scrollLeft = drag.left - (event.clientX - drag.x);
      scroller.scrollTop = drag.top - (event.clientY - drag.y);
    });
    const endDrag = (event) => {
      if (!drag || event.pointerId !== drag.id) return;
      drag = null;
      scroller.classList.remove("dragging");
    };
    scroller.addEventListener("pointerup", endDrag);
    scroller.addEventListener("pointercancel", endDrag);
    scroller.addEventListener("keydown", (event) => {
      if (event.key === "+" || event.key === "=") { event.preventDefault(); userZoomed = true; setZoom(zoom * Z_STEP, null); }
      else if (event.key === "-") { event.preventDefault(); userZoomed = true; setZoom(zoom / Z_STEP, null); }
      else if (event.key === "0") { event.preventDefault(); resetView(); }
    });
    $("#jrZoomIn").addEventListener("click", () => { userZoomed = true; setZoom(zoom * Z_STEP, null); });
    $("#jrZoomOut").addEventListener("click", () => { userZoomed = true; setZoom(zoom / Z_STEP, null); });
    modeButton.addEventListener("click", toggleMode);
    window.addEventListener("resize", () => {
      if (!svg || !isOpen()) return;
      // the stage has its new size one frame later
      requestAnimationFrame(() => {
        measure();
        if (!userZoomed) { zoom = zoomNear; applyScale(); center(); }
        else setZoom(zoom, null);
      });
    });

    // ------------------------------------------------------------ data
    const pending = () => (model ? model.unlocks.filter((u) => !u.seen && !seenNow.has(u.threshold)) : []);

    async function visible() {
      return isOpen() && !document.hidden && await invoke("window_visible").catch(() => false);
    }

    /** Inks the route (from the start, or only the new stretch when waypoints are new) and
     *  acknowledges the new waypoints once they have been shown. */
    async function play() {
      if (busy || !model || !isOpen()) return;
      const run = {};
      busy = run;
      try {
        await ensureMap();
        if (!svg || busy !== run) return;
        if (busy !== run) return;
        if (!await visible()) {
          // the window is hidden: draw the map as it stands; the ink-in plays when the window is shown
          draw(null);
          if (marker && !userZoomed) { measure(); zoom = zoomNear; applyScale(); center(); }
          return;
        }
        const fresh = pending();
        let from = 0;
        if (fresh.length && drawn) {
          const lastSeen = model.unlocks.filter((u) => u.seen || seenNow.has(u.threshold)).map((u) => u.threshold).filter((n) => n <= (model.total ?? 0));
          from = lastSeen.length ? fractionAt(Math.max(...lastSeen)) * 1000 : 0;
        }
        draw(drawn && !fresh.length ? null : from);
        drawn = true;
        if (marker && !userZoomed) { measure(); zoom = zoomNear; applyScale(); center(); }
        if (fresh.length) {
          const waitMs = reduced.matches ? 0 : 2800;
          await new Promise((resolve) => setTimeout(resolve, waitMs));
          if (busy !== run || !await visible()) return;
          const thresholds = fresh.map((u) => u.threshold);
          await invoke("mark_journey_seen", { profileId: model.profile_id, thresholds });
          if (scopeKey !== scope()) return;
          thresholds.forEach((n) => seenNow.add(n));
          if (busy === run && isOpen()) showCard(WAYPOINTS.indexOf(Math.max(...thresholds)), true);
        }
      } catch (error) {
        onError(error);
      } finally {
        if (busy === run) busy = null;
      }
    }

    function render() {
      renderLine();
      renderForm();
      if (svg && model) { labels(); }
      if (svg && model && !busy) draw(null);
    }

    function leave() {
      busy = null;
      drawn = false;
    }

    async function load(animate = true) {
      const key = scope();
      if (key !== scopeKey) {
        scopeKey = key;
        leave();
        model = null;
        seenNow.clear();
      }
      const id = ++request;
      try {
        const result = await invoke("get_journey");
        if (id !== request || key !== scope()) return;
        model = result;
        render();
        if (isOpen() && animate) play();
        else if (isOpen() && svg) draw(null);
      } catch (error) {
        console.error(error);
      }
    }

    async function open() {
      drawn = false;
      busy = null;
      render();
      await ensureMap();
      if (!svg) return;
      measure();
      if (!userZoomed || !zoom) { zoom = zoomNear; applyScale(); }
      play();
    }

    return { load, open, leave, render, play };
  }

  window.Journey = { create, WAYPOINTS };
})();
