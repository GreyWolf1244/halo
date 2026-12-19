// Spring motion for Halo. One damped-spring integrator drives JS animations
// (pill morphs, count-ups); the same physics generates CSS linear() easings so
// keyframe animations spring too. Reduce motion makes everything land instantly.

export const motion = { reduced: false };

export function setReducedMotion(on) {
  motion.reduced = !!on;
  document.documentElement.classList.toggle('reduce-motion', !!on);
}

/** Sample a unit spring (0 -> 1) into points for CSS linear(). */
export function springCurve({ stiffness = 170, damping = 20, mass = 1, steps = 60 } = {}) {
  const pts = [];
  let x = 0, v = 0;
  const dt = 1 / 120;
  let t = 0;
  // simulate until settled (max 2 s)
  const samples = [];
  while (t < 2) {
    const a = (-stiffness * (x - 1) - damping * v) / mass;
    v += a * dt;
    x += v * dt;
    t += dt;
    samples.push([t, x]);
    if (Math.abs(x - 1) < 0.0005 && Math.abs(v) < 0.005) break;
  }
  const total = samples[samples.length - 1][0];
  for (let i = 0; i <= steps; i++) {
    const target = (i / steps) * total;
    const s = samples.find(([tt]) => tt >= target) || samples[samples.length - 1];
    pts.push(+s[1].toFixed(4));
  }
  pts[pts.length - 1] = 1;
  return { easing: `linear(${pts.join(', ')})`, duration: Math.round(total * 1000) };
}

export function installSpringEasings() {
  if (!(window.CSS && CSS.supports && CSS.supports('transition-timing-function', 'linear(0, 1)'))) return;
  const root = document.documentElement.style;
  // Gentle, professional: a hint of overshoot, never bouncy.
  root.setProperty('--spring', springCurve({ stiffness: 220, damping: 24 }).easing);
  root.setProperty('--spring-soft', springCurve({ stiffness: 160, damping: 26 }).easing);
}

/**
 * Animate a value with a spring. Returns a handle with .set(target) to retarget
 * mid-flight (keeps velocity), and .stop().
 */
export function spring(from, { stiffness = 260, damping = 26, mass = 1, onUpdate, onRest, precision = 0.01 } = {}) {
  const s = { value: from, target: from, velocity: 0, raf: 0, stiffness, damping, mass };
  const tick = (last) => (now) => {
    const dt = Math.min(0.032, (now - last) / 1000 || 0.016);
    const a = (-s.stiffness * (s.value - s.target) - s.damping * s.velocity) / s.mass;
    s.velocity += a * dt;
    s.value += s.velocity * dt;
    if (Math.abs(s.value - s.target) < precision && Math.abs(s.velocity) < precision * 10) {
      s.value = s.target;
      s.velocity = 0;
      s.raf = 0;
      onUpdate && onUpdate(s.value);
      onRest && onRest(s.value);
      return;
    }
    onUpdate && onUpdate(s.value);
    s.raf = requestAnimationFrame(tick(now));
  };
  s.set = (target, opts = {}) => {
    s.target = target;
    if (opts.stiffness) s.stiffness = opts.stiffness;
    if (opts.damping) s.damping = opts.damping;
    if (opts.velocity !== undefined) s.velocity = opts.velocity;
    if (motion.reduced || opts.immediate) {
      cancelAnimationFrame(s.raf);
      s.raf = 0;
      s.value = target;
      s.velocity = 0;
      onUpdate && onUpdate(target);
      onRest && onRest(target);
      return s;
    }
    if (!s.raf) s.raf = requestAnimationFrame(tick(performance.now()));
    return s;
  };
  s.jump = (v) => { cancelAnimationFrame(s.raf); s.raf = 0; s.value = s.target = v; s.velocity = 0; onUpdate && onUpdate(v); return s; };
  s.stop = () => { cancelAnimationFrame(s.raf); s.raf = 0; };
  return s;
}

/** Count a number up into an element. `fmt` turns the value into text. */
export function countUp(el, to, fmt = (v) => Math.round(v).toLocaleString(), { duration = 900, from = 0 } = {}) {
  if (!el) return;
  if (motion.reduced || !isFinite(to)) { el.textContent = fmt(to); return; }
  const start = performance.now();
  const ease = (t) => 1 - Math.pow(1 - t, 4);
  const step = (now) => {
    const t = Math.min(1, (now - start) / duration);
    el.textContent = fmt(from + (to - from) * ease(t));
    if (t < 1) requestAnimationFrame(step);
  };
  requestAnimationFrame(step);
}

/** Run count-ups for every [data-count] inside root. */
export function countAll(root) {
  root.querySelectorAll('[data-count]').forEach((el, i) => {
    const to = parseFloat(el.dataset.count);
    const dec = parseInt(el.dataset.dec || '0', 10);
    const pre = el.dataset.pre || '';
    const suf = el.dataset.suf || '';
    const fmt = (v) => pre + (dec ? v.toFixed(dec) : Math.round(v).toLocaleString()) + suf;
    setTimeout(() => countUp(el, to, fmt), motion.reduced ? 0 : i * 40);
  });
}

/** Give children a --i index for CSS stagger. */
export function indexChildren(el) {
  [...el.children].forEach((c, i) => c.style.setProperty('--i', i));
}

/** Measure SVG paths marked .chart-line so they can draw in. */
export function prepareLines(root) {
  root.querySelectorAll('path.chart-line').forEach((p) => {
    try { p.style.setProperty('--len', Math.ceil(p.getTotalLength()) + 1); } catch { p.style.setProperty('--len', 2000); }
  });
}

/** Donut segments grow from 0 after mount. */
export function growDonut(root) {
  const segs = root.querySelectorAll('circle.donut-seg');
  segs.forEach((c) => {
    const final = c.getAttribute('data-dash');
    if (motion.reduced) { c.style.strokeDasharray = final; return; }
    c.style.strokeDasharray = `0 ${c.dataset.circ}`;
    requestAnimationFrame(() => requestAnimationFrame(() => { c.style.strokeDasharray = final; }));
  });
}
