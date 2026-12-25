"use strict";
const $ = (q, el = document) => el.querySelector(q);
const $$ = (q, el = document) => [...el.querySelectorAll(q)];
const still = matchMedia("(prefers-reduced-motion: reduce)");

// ---- navigation ----------------------------------------------------------------------
{
  const bar = $(".bar"), menu = $(".menu"), links = $$("nav a[href^='#']");
  const open = on => {
    bar.classList.toggle("open", on);
    menu.setAttribute("aria-expanded", on);
    menu.textContent = on ? "Close" : "Menu";
  };
  menu.addEventListener("click", () => open(!bar.classList.contains("open")));
  $("nav").addEventListener("click", e => { if (e.target.closest("a")) open(false); });
  document.addEventListener("click", e => { if (!bar.contains(e.target)) open(false); });
  document.addEventListener("keydown", e => {
    if (e.key === "Escape" && bar.classList.contains("open")) { open(false); menu.focus(); }
  });

  // Mark the section being read: the last one whose top has passed a third of the screen.
  const sections = links.map(a => $(a.hash));
  const mark = () => {
    const at = sections.findLastIndex(s => s.getBoundingClientRect().top < innerHeight / 3);
    links.forEach((a, i) => i === at ? a.setAttribute("aria-current", "true") : a.removeAttribute("aria-current"));
  };
  addEventListener("scroll", mark, { passive: true });
  mark();
}

// ---- the hero: one preset per stretch of scrolling ---------------------------------------
{
  // Effects and equalizer gains (dB) from presets/*.fac.
  const presets = [
    { words: "for music", clarity: 3.9, ambience: 2.8, surround: 2.8, dynamic: 1.6, bass: 4.7, eq: [0, 2, 2, 1, 0, 0, 0, -1, 0, 2] },
    { words: "for movies", clarity: 4.7, ambience: 0, surround: 3.9, dynamic: 6.7, bass: 2.8, eq: [0, 0, 2, 0, 2, 2, 1, -1, 0, 2] },
    { words: "for games", clarity: 2.8, ambience: 0, surround: 0, dynamic: 6.7, bass: 2.8, eq: [0, 0, 2, 2, 2, 0, -1, -1, 2, 2] },
    { words: "for voices", clarity: 5.7, ambience: 0, surround: 0, dynamic: 7.5, bass: 0, eq: [0, -4, -2, 2, 4, 5, 3, 3, 5, -11] },
  ];
  const LOCK = 1150; // ms: until the new slide has arrived
  const hero = $(".hero"), stage = $(".stage"), line = $(".swap > span"), disc = $(".disc");
  const photos = $$("img", disc), tabs = $$(".tabs button"), faders = $$(".faders li"), bars = $$(".eq i");
  let slide = 0, lockedUntil = 0, hold = 0, jumping = false, jumpEnd = 0, seen = false, swap = 0;

  const loadPhotos = () => { for (const p of photos) if (p.dataset.src) { p.src = p.dataset.src; delete p.dataset.src; } };
  document.readyState === "complete" ? loadPhotos() : addEventListener("load", loadPhotos);

  const setContent = n => {
    line.textContent = presets[n].words;
    photos.forEach((p, i) => { p.hidden = i !== n; });
  };
  const setLevels = n => {
    for (const f of faders) {
      const v = presets[n][f.dataset.effect];
      f.style.setProperty("--v", v / 10);
      $("output", f).textContent = v.toFixed(1);
    }
    bars.forEach((b, i) => b.style.setProperty("--g", .5 + presets[n].eq[i] / 24));
    tabs.forEach((t, i) => t.setAttribute("aria-pressed", i === n));
  };
  const show = async (n, animate) => {
    if (n === slide) return;
    slide = n;
    loadPhotos();
    setLevels(n);
    const run = ++swap;
    for (const el of [line, disc]) el.getAnimations().forEach(a => a.cancel());
    if (!animate || still.matches) return setContent(n);
    // The old one leaves first; only then does the new one come in.
    const out = { easing: "cubic-bezier(.5,0,.9,.4)", fill: "forwards" };
    line.animate({ transform: ["none", "translateY(-110%)"] }, { ...out, duration: 250 });
    disc.animate({ transform: ["none", "rotate(90deg) scale(.6)"], opacity: [1, 0] }, { ...out, duration: 280 });
    await new Promise(r => setTimeout(r, 380));
    if (run !== swap) return;
    setContent(n);
    for (const el of [line, disc]) el.getAnimations().forEach(a => a.cancel());
    line.animate({ transform: ["translateY(110%)", "none"] }, { duration: 550, easing: "cubic-bezier(.22,1,.36,1)" });
    disc.animate({ transform: ["rotate(-120deg) scale(.6)", "none"] }, { duration: 750, easing: "cubic-bezier(.3,1.45,.5,1)" });
    disc.animate({ opacity: [0, 1] }, { duration: 200 });
  };

  const top = () => hero.getBoundingClientRect().top + scrollY - parseFloat(getComputedStyle(stage).top);
  const length = () => hero.offsetHeight - stage.offsetHeight;
  const locked = () => performance.now() < lockedUntil;
  const goTo = y => scrollTo({ top: y, behavior: "instant" });
  const lockAt = y => { hold = y; lockedUntil = performance.now() + LOCK; goTo(y); };

  const onScroll = () => {
    if (locked()) { if (Math.abs(scrollY - hold) > 1) goTo(hold); return; }
    const p = (scrollY - top()) / length() * presets.length;
    const target = Math.max(0, Math.min(presets.length - 1, Math.floor(p)));
    const first = !seen;
    seen = true;
    if (jumping) {
      clearTimeout(jumpEnd);
      jumpEnd = setTimeout(() => { jumping = false; onScroll(); }, 160);
      return;
    }
    if (target === slide) return;
    // A small margin, so stopping right on a border does not flip back and forth.
    if (target === slide + 1 && p < target + .06) return;
    if (target === slide - 1 && p > slide - .06) return;
    // Arriving from elsewhere (reload, a link, past either end): show it without holding the page.
    if (first || p <= 0 || p >= presets.length || still.matches) return void show(target, !first);
    const next = slide + Math.sign(target - slide);
    const inside = next > slide ? .15 : .85;
    show(next, true);
    lockAt(top() + (next + inside) / presets.length * length());
  };
  addEventListener("scroll", onScroll, { passive: true });
  onScroll();

  const stop = e => { if (locked() && e.cancelable) e.preventDefault(); };
  addEventListener("wheel", stop, { passive: false });
  addEventListener("touchmove", stop, { passive: false });
  addEventListener("keydown", e => {
    if (!locked() || e.target.closest?.("a, button, input")) return;
    if (["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End", " "].includes(e.key)) e.preventDefault();
  });

  tabs.forEach((t, i) => t.addEventListener("click", () => {
    if (i === slide) return;
    show(i, true);
    lockAt(top() + (i + .5) / presets.length * length());
  }));
  // Links within the page scroll past the presets without stopping at each.
  document.addEventListener("click", e => {
    if (!e.target.closest("a[href^='#']")) return;
    lockedUntil = 0;
    jumping = true;
    clearTimeout(jumpEnd);
    jumpEnd = setTimeout(() => { jumping = false; }, 400);
  });
}

// ---- pause what moves by itself ------------------------------------------------------------
{
  const button = $(".pause");
  button.addEventListener("click", () => {
    const paused = document.documentElement.classList.toggle("paused");
    button.setAttribute("aria-pressed", paused);
  });
}

// ---- the player: both versions run together, one of them is heard -----------------------------
{
  const play = $(".play"), [original, tonelift] = $$(".ab button"), match = $("#match"), note = $(".note"), canvas = $("canvas");
  const LOUDER = 10 ** (-4.9 / 20); // measured: -25.4 and -20.5 LUFS
  const COLORS = ["#ff8468", "#f6c65b", "#7fd6ab", "#7dbcf5"], BARS = 28;
  let audio = null, on = true, playing = false, loading = false;
  const levels = new Float32Array(BARS);

  const mix = () => {
    if (!audio) return;
    const t = audio.ctx.currentTime;
    audio.dry.gain.setTargetAtTime(on ? 0 : 1, t, .015);
    audio.wet.gain.setTargetAtTime(on ? (match.checked ? LOUDER : 1) : 0, t, .015);
  };
  const choose = v => {
    on = v;
    original.setAttribute("aria-pressed", !v);
    tonelift.setAttribute("aria-pressed", v);
    mix();
  };
  original.addEventListener("click", () => choose(false));
  tonelift.addEventListener("click", () => choose(true));
  match.addEventListener("change", mix);

  const load = async ctx => {
    const get = async name => {
      const r = await fetch(`audio/${name}.mp3`);
      if (!r.ok) throw new Error(r.status);
      return ctx.decodeAudioData(await r.arrayBuffer());
    };
    const buffers = await Promise.all([get("original"), get("tonelift")]);
    const analyser = ctx.createAnalyser();
    analyser.fftSize = 4096;
    analyser.smoothingTimeConstant = .75;
    analyser.minDecibels = -90;
    analyser.maxDecibels = -12;
    analyser.connect(ctx.destination);
    const at = ctx.currentTime + .05;
    const [dry, wet] = buffers.map(buffer => {
      const source = new AudioBufferSourceNode(ctx, { buffer, loop: true });
      const gain = new GainNode(ctx, { gain: 0 });
      source.connect(gain).connect(analyser);
      source.start(at);
      return gain;
    });
    return { ctx, analyser, dry, wet, data: new Uint8Array(analyser.frequencyBinCount) };
  };

  const g = canvas.getContext("2d");
  const color = i => {
    const x = i / (BARS - 1) * (COLORS.length - 1), k = Math.min(COLORS.length - 2, Math.floor(x)), f = x - k;
    const rgb = h => [1, 3, 5].map(j => parseInt(h.slice(j, j + 2), 16));
    const a = rgb(COLORS[k]), b = rgb(COLORS[k + 1]);
    return `rgb(${a.map((v, j) => Math.round(v + (b[j] - v) * f))})`;
  };
  const colors = Array.from({ length: BARS }, (_, i) => color(i));
  const draw = () => {
    const { width: w, height: h } = canvas, step = w / BARS;
    g.clearRect(0, 0, w, h);
    levels.forEach((v, i) => {
      const bar = Math.max(6, v * h);
      g.fillStyle = colors[i];
      g.fillRect(i * step + step * .15, h - bar, step * .7, bar);
    });
  };
  const frame = () => {
    if (!playing) return;
    audio.analyser.getByteFrequencyData(audio.data);
    const hz = audio.ctx.sampleRate / audio.analyser.fftSize;
    for (let i = 0; i < BARS; i++) {
      const lo = 35 * (14000 / 35) ** (i / BARS), hi = 35 * (14000 / 35) ** ((i + 1) / BARS);
      let peak = 0;
      for (let b = Math.floor(lo / hz); b <= Math.ceil(hi / hz); b++) peak = Math.max(peak, audio.data[b]);
      levels[i] = peak / 255;
    }
    draw();
    requestAnimationFrame(frame);
  };
  // Until it plays: a resting shape.
  levels.forEach((_, i) => { levels[i] = .18 + .14 * Math.sin(i * .9) + .1 * Math.sin(i * .37); });
  draw();

  play.addEventListener("click", async () => {
    if (loading) return;
    note.textContent = "";
    if (playing) {
      playing = false;
      play.textContent = "Play";
      return void audio.ctx.suspend();
    }
    let ctx = audio?.ctx;
    try {
      if (!ctx) {
        ctx = new AudioContext(); // made on the click: browsers only allow sound after one
        loading = true;
        play.textContent = "Loading";
        audio = await load(ctx);
      }
      await ctx.resume();
      mix();
      playing = true;
      play.textContent = "Pause";
      if (!still.matches) frame();
    } catch {
      if (!audio) ctx?.close();
      play.textContent = "Play";
      note.textContent = "The music did not load. Check your connection, then press Play again.";
    }
    loading = false;
  });
}

// ---- a Copy button on each command ---------------------------------------------------------
if (navigator.clipboard) for (const pre of $$("pre")) {
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = "Copy";
  button.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(pre.textContent + "\n");
      button.textContent = "Copied";
    } catch {
      button.textContent = "Select the text to copy it";
    }
    setTimeout(() => { button.textContent = "Copy"; }, 2000);
  });
  const box = document.createElement("div");
  box.className = "command";
  pre.replaceWith(box);
  box.append(pre, button);
}
