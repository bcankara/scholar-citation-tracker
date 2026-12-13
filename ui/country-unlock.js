"use strict";
(() => {
  const $ = (s, r = document) => r.querySelector(s);
  const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

  document.addEventListener("error", (e) => {
    const img = e.target;
    if (img && img.classList && img.classList.contains("flag-img")) {
      const box = img.closest(".flag-box");
      if (box) box.classList.add("flag-err");
    }
  }, true);

  function flagHtml(code, cls) {
    const c = String(code || "").trim().toUpperCase();
    const lc = c.toLowerCase();
    const valid = /^[a-z]{2}$/.test(lc);
    if (!valid) {
      return `<span class="flag-box flag-err ${esc(cls || "")}" data-code="${esc(c)}"><span class="flag-fallback">${esc(c || "?")}</span></span>`;
    }
    return `<span class="flag-box ${esc(cls || "")}" data-code="${esc(c)}"><img class="flag-img" src="vendor/flags/${lc}.svg" alt="" loading="lazy"><span class="flag-fallback">${esc(c)}</span></span>`;
  }

  let audioCtx = null;
  function getAudio(enabled) {
    if (!enabled) return null;
    try {
      if (!audioCtx) {
        const Ctx = window.AudioContext || window.webkitAudioContext;
        if (!Ctx) return null;
        audioCtx = new Ctx();
      }
      if (audioCtx.state === "suspended") audioCtx.resume();
      return audioCtx;
    } catch {
      return null;
    }
  }

  function playSparkleChime(stepIdx, enabled) {
    const ctx = getAudio(enabled);
    if (!ctx) return;
    try {
      const now = ctx.currentTime;
      const pentatonic = [523.25, 587.33, 659.25, 783.99, 880.0, 1046.5];
      const base = pentatonic[stepIdx % pentatonic.length];

      const master = ctx.createGain();
      master.gain.setValueAtTime(0.0001, now);
      master.gain.linearRampToValueAtTime(0.11, now + 0.015);
      master.gain.exponentialRampToValueAtTime(0.0001, now + 0.44);
      master.connect(ctx.destination);

      const osc1 = ctx.createOscillator();
      osc1.type = "sine";
      osc1.frequency.setValueAtTime(base, now);
      osc1.frequency.exponentialRampToValueAtTime(base * 1.5, now + 0.14);
      osc1.connect(master);
      osc1.start(now);
      osc1.stop(now + 0.45);

      const osc2 = ctx.createOscillator();
      const g2 = ctx.createGain();
      osc2.type = "triangle";
      osc2.frequency.setValueAtTime(base * 2, now + 0.04);
      g2.gain.setValueAtTime(0.35, now + 0.04);
      osc2.connect(g2);
      g2.connect(master);
      osc2.start(now + 0.04);
      osc2.stop(now + 0.36);
    } catch { /* audio blocked or unavailable */ }
  }

  function playLandTick(enabled) {
    const ctx = getAudio(enabled);
    if (!ctx) return;
    try {
      const now = ctx.currentTime;
      const g = ctx.createGain();
      g.gain.setValueAtTime(0.0001, now);
      g.gain.linearRampToValueAtTime(0.055, now + 0.006);
      g.gain.exponentialRampToValueAtTime(0.0001, now + 0.08);
      g.connect(ctx.destination);

      const osc = ctx.createOscillator();
      osc.type = "sine";
      osc.frequency.setValueAtTime(420, now);
      osc.frequency.exponentialRampToValueAtTime(660, now + 0.06);
      osc.connect(g);
      osc.start(now);
      osc.stop(now + 0.09);
    } catch { /* audio blocked or unavailable */ }
  }

  /** A copy of the stage picture (`html`) travels along an arc to `endRect`. */
  function flyToTarget(html, startRect, endRect, durationMs) {
    return new Promise((resolve) => {
      const clone = document.createElement("div");
      clone.className = "c-flying-flag";
      clone.style.left = `${startRect.left}px`;
      clone.style.top = `${startRect.top}px`;
      clone.style.width = `${startRect.width}px`;
      clone.style.height = `${startRect.height}px`;
      clone.innerHTML = html;
      document.body.appendChild(clone);

      const dx = (endRect.left + endRect.width / 2) - (startRect.left + startRect.width / 2);
      const dy = (endRect.top + endRect.height / 2) - (startRect.top + startRect.height / 2);
      const arcLift = Math.max(24, Math.min(68, Math.abs(dy) * 0.25));
      const cpX = dx * 0.45;
      const cpY = Math.min(0, dy) - arcLift;

      const startTime = performance.now();
      function step(now) {
        if (!clone.isConnected) { resolve(); return; }
        const rawT = Math.min(1, (now - startTime) / durationMs);
        const t = rawT < 0.5 ? 4 * rawT * rawT * rawT : 1 - Math.pow(-2 * rawT + 2, 3) / 2;
        const omt = 1 - t;

        const x = 2 * omt * t * cpX + t * t * dx;
        const y = 2 * omt * t * cpY + t * t * dy;
        const w = startRect.width + (endRect.width - startRect.width) * t;
        const h = startRect.height + (endRect.height - startRect.height) * t;

        clone.style.width = `${w}px`;
        clone.style.height = `${h}px`;
        clone.style.transform = `translate3d(${x + (startRect.width - w) / 2}px, ${y + (startRect.height - h) / 2}px, 0)`;

        if (rawT < 1) requestAnimationFrame(step);
        else {
          clone.remove();
          resolve();
        }
      }
      requestAnimationFrame(step);
    });
  }

  /** One runner plays two kinds of arrivals on the same stage card: new countries (`run`) and new
   *  milestones (`runMilestones`). They never play at the same time. `opts` holds the country callbacks;
   *  `opts.milestone` the milestone ones (getName, getTierText, getDateLine, badgeHtml, getTargetEl,
   *  onPrepare, onReveal, onMarkSeen, onFinish). */
  function createRunner(opts) {
    let runId = 0;
    let active = false;
    let paused = false;
    let pauseResolver = null;
    let queue = [];
    let currentIdx = 0;
    let wired = false;
    let current = null; // the ops of the run in progress

    const sleep = (ms, id) => new Promise((r) => setTimeout(() => r(runId === id), ms));

    async function waitIfPaused(id) {
      while (paused && runId === id) {
        await new Promise((r) => { pauseResolver = r; });
      }
      return runId === id;
    }

    // what differs between the two kinds
    const countryOps = {
      kickerKey: "cu.kicker",
      skipKey: "cu.skip",
      barAlways: false,
      card: "#countriesCard",
      stageHtml: (c) => flagHtml(c.code, "flag-lg"),
      flightHtml: (c) => `${flagHtml(c.code, "flag-fill")}<span class="c-flying-pill">+${c.count || 1}</span>`,
      text: (c) => {
        const n = c.count || 1;
        const first = opts.formatDate(c.first_date, c.first_precision);
        return {
          name: opts.getCountryName(c.code),
          delta: opts.t(n === 1 ? "cu.delta_1" : "cu.delta", { n: opts.formatNumber(n) }),
          sub: [opts.t("panel.countries_first", { date: first }), c.first_institution].filter(Boolean).join(" · "),
        };
      },
      prepare: (c) => opts.onPrepareTile(c.code),
      target: (c) => opts.getTargetFlagEl(c.code),
      reveal: (c) => opts.onRevealTile(c.code, true),
      markSeen: (list) => opts.onMarkSeen(list.map((c) => c.code)),
      finish: () => opts.onFinish(),
      doneToast: (n) => opts.t("cu.done_toast", { n: opts.formatNumber(n) }),
    };
    const milestoneOps = () => {
      const m = opts.milestone;
      return {
        kickerKey: "ms.kicker",
        skipKey: "ms.skip",
        barAlways: true,
        card: "#milestonesCard",
        stageHtml: (x) => `<span class="ms-stage-badge">${m.badgeHtml(x, 96)}</span>`,
        flightHtml: (x) => `<span class="ms-stage-badge ms-fly">${m.badgeHtml(x, 44)}</span>`,
        text: (x) => ({ name: m.getName(x), delta: m.getTierText(x), sub: m.getDateLine(x) }),
        prepare: (x) => m.onPrepare(x),
        target: (x) => m.getTargetEl(x),
        reveal: (x) => m.onReveal(x),
        markSeen: (list) => m.onMarkSeen(list),
        finish: () => m.onFinish(),
        doneToast: null,
      };
    };

    function hideStage() {
      const stage = $("#countryUnlockStage");
      if (stage) stage.hidden = true;
    }

    function cleanupClones() {
      document.querySelectorAll(".c-flying-flag").forEach((el) => el.remove());
    }

    function cancel() {
      runId++;
      active = false;
      paused = false;
      if (pauseResolver) { pauseResolver(); pauseResolver = null; }
      queue = [];
      hideStage();
      cleanupClones();
    }

    function showStage(ops, item, stepText, isCascade, pct) {
      const stage = $("#countryUnlockStage");
      const stepEl = $("#cuStep");
      if (stepText) {
        stepEl.textContent = stepText;
        stepEl.hidden = false;
      } else {
        stepEl.hidden = true;
      }
      $("#cuKicker").textContent = opts.t(ops.kickerKey);
      $("#cuSkip span").textContent = opts.t(ops.skipKey);

      const wrap = $("#cuFlagWrap");
      wrap.classList.remove("c-flag-sheen");
      wrap.classList.toggle("ms-stage", ops !== countryOps);
      wrap.innerHTML = ops.stageHtml(item);
      void wrap.offsetWidth;
      wrap.classList.add("c-flag-sheen");

      const ring = $("#cuRing");
      ring.style.animation = "none";
      void ring.offsetWidth;
      ring.style.animation = "";

      const text = ops.text(item);
      $("#cuName").textContent = text.name;
      $("#cuDelta").textContent = text.delta;
      $("#cuSub").textContent = text.sub;

      const bar = $("#cuCascadeBar");
      bar.hidden = !(isCascade || ops.barAlways);
      $("#cuProgress").parentElement.hidden = !isCascade;
      $("#cuPause").hidden = !isCascade;
      if (isCascade) {
        $("#cuProgress").style.width = `${pct}%`;
        $("#cuPause").textContent = opts.t(paused ? "cu.resume" : "cu.pause");
      }

      stage.hidden = false;
    }

    async function skipAll() {
      if (!active) return;
      const id = ++runId;
      const ops = current;
      paused = false;
      if (pauseResolver) { pauseResolver(); pauseResolver = null; }
      hideStage();
      cleanupClones();

      const remaining = queue.slice(currentIdx);
      queue = [];
      if (!remaining.length) {
        active = false;
        ops.finish();
        return;
      }

      ops.markSeen(remaining);

      for (let i = 0; i < remaining.length; i++) {
        if (runId !== id) return;
        ops.reveal(remaining[i]);
        playLandTick(opts.soundEnabled());
        await sleep(80, id);
      }
      if (runId === id) {
        active = false;
        ops.finish();
        if (ops.doneToast) opts.toast(ops.doneToast(remaining.length));
      }
    }

    function wireOnce() {
      if (wired) return;
      wired = true;
      $("#cuPause").addEventListener("click", () => {
        paused = !paused;
        $("#cuPause").textContent = opts.t(paused ? "cu.resume" : "cu.pause");
        if (!paused && pauseResolver) {
          pauseResolver();
          pauseResolver = null;
        }
      });
      $("#cuSkip").addEventListener("click", skipAll);
    }

    async function play(items, isCascade, ops) {
      if (!items || !items.length) return;
      wireOnce();
      const id = ++runId;
      current = ops;
      active = true;
      paused = false;
      queue = [...items];
      currentIdx = 0;
      const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
      const total = items.length;

      for (let i = 0; i < total; i++) {
        if (runId !== id) return;
        if (!(await waitIfPaused(id))) return;

        currentIdx = i;
        const c = items[i];
        const stepText = isCascade ? `${i + 1} / ${total}` : null;
        const pct = Math.round(((i + 1) / total) * 100);

        playSparkleChime(i, opts.soundEnabled());
        showStage(ops, c, stepText, isCascade, pct);

        const holdMs = !isCascade
          ? (reduced ? 720 : 950)
          : reduced
            ? 380
            : (total > 20 ? 320 : i >= 8 ? 480 : 720);

        if (!(await sleep(holdMs, id))) return;
        if (!(await waitIfPaused(id))) return;

        if (reduced) {
          hideStage();
          ops.reveal(c);
          ops.markSeen([c]);
          playLandTick(opts.soundEnabled());
          if (i < total - 1 && !(await sleep(140, id))) return;
          continue;
        }

        ops.prepare(c);

        const card = $(ops.card);
        if (card) {
          const rect = card.getBoundingClientRect();
          if (rect.bottom > window.innerHeight || rect.top < 0) {
            card.scrollIntoView({ behavior: "smooth", block: "nearest" });
            if (!(await sleep(160, id))) return;
          }
        }

        const startEl = $("#cuFlagWrap");
        const endEl = ops.target(c);
        const startRect = startEl ? startEl.getBoundingClientRect() : null;
        const endRect = endEl ? endEl.getBoundingClientRect() : null;

        hideStage();
        if (startRect && endRect && endRect.width > 0) {
          const flightMs = !isCascade ? 460 : (total > 20 ? 230 : i >= 8 ? 300 : 420);
          await flyToTarget(ops.flightHtml(c), startRect, endRect, flightMs);
          if (runId !== id) return;
        }

        ops.reveal(c);
        ops.markSeen([c]);
        playLandTick(opts.soundEnabled());

        if (i < total - 1) {
          const gapMs = total > 20 ? 55 : i >= 8 ? 85 : 140;
          if (!(await sleep(gapMs, id))) return;
        }
      }

      if (runId === id) {
        hideStage();
        queue = [];
        active = false;
        ops.finish();
        if (isCascade && ops.doneToast) {
          opts.toast(ops.doneToast(total));
        }
      }
    }

    return {
      isActive: () => active,
      cancel,
      run: (items, isCascade) => play(items, isCascade, countryOps),
      runMilestones: (items) => play(items, items.length > 1, milestoneOps()),
    };
  }

  window.CountryUnlock = {
    flagHtml,
    playSparkleChime,
    playLandTick,
    createRunner,
  };
})();
