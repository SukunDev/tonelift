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

// ---- pause what moves by itself ------------------------------------------------------------
{
  const button = $(".pause");
  button.addEventListener("click", () => {
    const paused = document.documentElement.classList.toggle("paused");
    button.setAttribute("aria-pressed", paused);
  });
}

// ---- the sound: both recordings run together, `share` is how much of Tonelift is heard ----------
const sound = {
  share: 1, playing: false, loading: false, failed: false, match: false,
  audio: null, start: 0, watchers: [],
  changed() { for (const f of this.watchers) f(); },
  mix() {
    if (!this.audio) return;
    const { ctx, dry, wet } = this.audio, t = ctx.currentTime;
    const louder = 10 ** (-4.9 / 20); // measured: -25.4 and -20.5 LUFS
    dry.gain.setTargetAtTime(1 - this.share, t, .02);
    wet.gain.setTargetAtTime(this.share * (this.match ? louder : 1), t, .02);
  },
  set(share) { this.share = share; this.mix(); this.changed(); },
  async load(ctx) {
    const get = async name => {
      const r = await fetch(`audio/${name}.mp3`);
      if (!r.ok) throw new Error(r.status);
      return ctx.decodeAudioData(await r.arrayBuffer());
    };
    const buffers = await Promise.all([get("original"), get("tonelift")]);
    const analyser = new AnalyserNode(ctx, { fftSize: 4096, smoothingTimeConstant: .75, minDecibels: -90, maxDecibels: -12 });
    analyser.connect(ctx.destination);
    this.start = ctx.currentTime + .05;
    const [dry, wet] = buffers.map(buffer => {
      const source = new AudioBufferSourceNode(ctx, { buffer, loop: true });
      const gain = new GainNode(ctx, { gain: 0 });
      source.connect(gain).connect(analyser);
      source.start(this.start);
      return gain;
    });
    this.length = buffers[0].duration;
    this.audio = { ctx, analyser, dry, wet };
  },
  // Where the song is, in seconds.
  get at() { return Math.max(0, this.audio.ctx.currentTime - this.start) % this.length; },
  async toggle() {
    if (this.loading) return;
    this.failed = false;
    if (this.playing) {
      this.playing = false;
      this.audio.ctx.suspend();
      return this.changed();
    }
    let ctx = this.audio?.ctx;
    this.loading = true;
    this.changed();
    try {
      if (!ctx) await this.load(ctx = new AudioContext()); // on a click: browsers only allow sound after one
      await ctx.resume();
      this.mix();
      this.playing = true;
    } catch {
      if (!this.audio) ctx?.close();
      this.failed = true;
    }
    this.loading = false;
    this.changed();
  },
};
const COLORS = ["#ff8468", "#f6c65b", "#7fd6ab", "#7dbcf5"];
const blend = (list, x) => {
  const at = x * (list.length - 1), k = Math.min(list.length - 2, Math.floor(at)), f = at - k;
  const rgb = h => [1, 3, 5].map(i => parseInt(h.slice(i, i + 2), 16));
  const a = rgb(list[k]), b = rgb(list[k + 1]);
  return `rgb(${a.map((v, i) => Math.round(v + (b[i] - v) * f))})`;
};
for (const button of $$(".play")) {
  const label = button.textContent;
  button.addEventListener("click", () => sound.toggle());
  sound.watchers.push(() => { button.textContent = sound.loading ? "Loading" : sound.playing ? "Pause" : label; });
}

// ---- the hero: the song flows from left to right, and Tonelift lifts it at the gate --------------
{
  const BANDS = 12, FPS = 30;
  const hero = $(".hero"), field = $(".field"), canvas = $("canvas", field), range = $("input", field), gate = $(".gate");
  const g = canvas.getContext("2d");
  // Back to front: treble to bass. The original's rows are dim shades of the wall's purple.
  const lit = Array.from({ length: BANDS }, (_, i) => blend(COLORS, i / (BANDS - 1)));
  const dim = Array.from({ length: BANDS }, (_, i) => blend(["#67599a", "#4a3e78", "#33295a"], i / (BANDS - 1)));
  let flow = 7; // seconds of song across the screen
  let data = null, frames = 0, w = 0, h = 0, time = 9, last = 0, visible = true, running = false;
  let pos = 1, goal = .45, speed = 0, held = false, lift = 0;

  const margin = () => Math.min(104, w * .3); // room for the two labels
  const size = () => {
    const scale = Math.min(devicePixelRatio || 1, 2);
    w = field.clientWidth; h = field.clientHeight;
    flow = Math.max(2.8, Math.min(8, w / 180));
    canvas.width = Math.round(w * scale); canvas.height = Math.round(h * scale);
    g.setTransform(scale, 0, 0, scale, 0, 0);
    // The waves stay below the words.
    const words = $(".pitch").getBoundingClientRect().bottom - field.getBoundingClientRect().top;
    lift = Math.max(h * .3, h - words - 40);
    gate.style.setProperty("--tall", `${lift - 12}px`);
    draw();
  };
  const value = (row, t) => {
    const x = ((t * FPS) % frames + frames) % frames, i = Math.floor(x), f = x - i, j = (i + 1) % frames;
    const s = f * f * (3 - 2 * f);
    return (data[row * frames + i] * (1 - s) + data[row * frames + j] * s) / 255;
  };
  const draw = () => {
    const x0 = margin() + pos * (w - 2 * margin());
    gate.style.setProperty("--at", `${x0}px`);
    if (!data || !w) return;
    g.clearRect(0, 0, w, h);
    const step = Math.max(4, w / 200), now = sound.playing ? sound.at : time;
    const peak = lift * .46;
    for (let i = BANDS - 1; i >= 0; i--) {
      // Rows nearer the front are lower on the screen.
      const y = h - (lift - peak * 1.05) * (i / (BANDS - 1)) ** 1.15 - 14;
      const line = (from, to, tone, after) => {
        if (to <= from) return;
        g.beginPath();
        g.moveTo(from, h);
        for (let x = from; ; x = Math.min(to, x + step)) {
          const t = now - (x - w / 2) / w * flow;
          let v = value(tone * BANDS + i, t);
          if (after) {
            // Just past the gate the wave rises from the original's height to Tonelift's.
            const k = Math.min(1, (x - x0) / 70), e = 1 - (1 - k) ** 3;
            v = value(i, t) * (1 - e) + v * e;
          }
          g.lineTo(x, y - v * peak);
          if (x >= to) break;
        }
        g.lineTo(to, h);
        g.closePath();
        g.fillStyle = after ? lit[i] : dim[i];
        g.fill();
      };
      line(0, x0, 0, false);
      line(x0, w, 1, true);
    }
  };
  const moving = () => !still.matches && !document.documentElement.classList.contains("paused");
  const frame = ms => {
    const dt = Math.min(.05, (ms - last) / 1000 || 0);
    last = ms;
    if (moving() || sound.playing) time = sound.playing ? sound.at : time + dt;
    // The gate follows on a spring.
    speed += ((goal - pos) * 170 - speed * 19) * dt;
    pos += speed * dt;
    draw();
    running = visible && (moving() || (sound.playing && !still.matches) || Math.abs(goal - pos) > .001 || Math.abs(speed) > .001);
    if (running) requestAnimationFrame(frame);
  };
  const wake = () => {
    if (still.matches) { pos = goal; speed = 0; return draw(); }
    if (!running && visible) { running = true; last = performance.now(); requestAnimationFrame(frame); }
  };
  const aim = (at, tell = true) => {
    goal = Math.max(0, Math.min(1, at));
    range.value = Math.round(goal * 100);
    // At either end only one of the two is heard.
    if (tell) sound.set(1 - Math.max(0, Math.min(1, (goal - .04) / .92)));
    wake();
  };
  const under = e => (e.clientX - field.getBoundingClientRect().left - margin()) / (w - 2 * margin());
  // A mouse moves the gate by passing over; a finger drags it. Scrolling up and down still works.
  hero.addEventListener("pointermove", e => {
    if (e.pointerType === "mouse" ? !e.target.closest("a, button") : held) aim(under(e));
  });
  range.addEventListener("pointerdown", e => { held = true; aim(under(e)); });
  for (const end of ["pointerup", "pointercancel"]) addEventListener(end, () => { held = false; });
  range.addEventListener("input", () => { if (!held) aim(range.value / 100); });
  // The Listen player's buttons move the gate too.
  sound.watchers.push(() => {
    if (sound.share === 0 && goal < .96) aim(1, false);
    if (sound.share === 1 && goal > .04 && sound.picked) aim(0, false);
    wake();
  });
  new IntersectionObserver(([e]) => { visible = e.isIntersecting; if (visible) wake(); }).observe(hero);
  new ResizeObserver(size).observe(field);
  document.fonts?.ready.then(size);
  $(".pause").addEventListener("click", () => setTimeout(wake));
  size();
  fetch("waves.bin").then(r => r.ok ? r.arrayBuffer() : Promise.reject()).then(b => {
    data = new Uint8Array(b);
    frames = data.length / BANDS / 2;
    wake(); // the gate sweeps in from the right, lighting the waves as it goes
  }).catch(() => { field.hidden = true; });
}

// ---- the Listen player ---------------------------------------------------------------------------
{
  const [original, tonelift] = $$(".ab button"), match = $("#match"), note = $(".note"), canvas = $(".player canvas");
  const BARS = 28, g = canvas.getContext("2d"), colors = Array.from({ length: BARS }, (_, i) => blend(COLORS, i / (BARS - 1)));
  const pick = share => { sound.picked = true; sound.set(share); sound.picked = false; };
  original.addEventListener("click", () => pick(0));
  tonelift.addEventListener("click", () => pick(1));
  match.addEventListener("change", () => { sound.match = match.checked; sound.mix(); });

  const levels = new Float32Array(BARS);
  const bins = new Uint8Array(2048);
  const draw = () => {
    const { width: w, height: h } = canvas, step = w / BARS;
    g.clearRect(0, 0, w, h);
    levels.forEach((v, i) => {
      const bar = Math.max(6, v * h);
      g.fillStyle = colors[i];
      g.fillRect(i * step + step * .15, h - bar, step * .7, bar);
    });
  };
  let running = false;
  const frame = () => {
    running = sound.playing && !still.matches;
    if (!running) return;
    const { analyser, ctx } = sound.audio, hz = ctx.sampleRate / analyser.fftSize;
    analyser.getByteFrequencyData(bins);
    for (let i = 0; i < BARS; i++) {
      const lo = 35 * 400 ** (i / BARS), hi = 35 * 400 ** ((i + 1) / BARS);
      let peak = 0;
      for (let b = Math.floor(lo / hz); b <= Math.ceil(hi / hz); b++) peak = Math.max(peak, bins[b]);
      levels[i] = peak / 255;
    }
    draw();
    requestAnimationFrame(frame);
  };
  // Until it plays: a resting shape.
  levels.forEach((_, i) => { levels[i] = .18 + .14 * Math.sin(i * .9) + .1 * Math.sin(i * .37); });
  draw();
  sound.watchers.push(() => {
    original.setAttribute("aria-pressed", sound.share < .5);
    tonelift.setAttribute("aria-pressed", sound.share >= .5);
    note.textContent = sound.failed ? "The music did not load. Check your connection, then press Play again." : "";
    if (!running) frame();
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
