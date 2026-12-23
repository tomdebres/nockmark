// A run drawn as a field of dots, in the order its attempts were tried, with its
// wins lit. Everything is laid out in whole device pixels: a dot smeared over two
// of them would make the rows shimmer.
import { count, dots } from '/assets/numbers.js';

const still = matchMedia('(prefers-reduced-motion: reduce)');
const narrow = matchMedia('(max-width: 820px)'); // where site.css changes too
const FILL_MS = 4000;
const LINE = 18; // the height of one label, as in site.css

const colour = name => getComputedStyle(document.documentElement).getPropertyValue(name).trim();

/** A context on `canvas` at `width` × `height` device pixels, shown at that size. */
function sheet(canvas, width, height, scale) {
  canvas.width = width;
  canvas.height = height;
  canvas.style.setProperty('width', `${width / scale}px`);
  canvas.style.setProperty('height', `${height / scale}px`);
  return canvas.getContext('2d');
}

/** Rows of `cols` dots, `pitch` apart, from the context's origin. `square` is the
 *  side of a win, near the size asked for and centred on its dot. */
function grid(cols, pitch, square) {
  const dot = Math.max(2, Math.round(pitch * .34)), inset = Math.floor((pitch - dot) / 2);
  const over = Math.max(1, Math.round((square - dot) / 2));
  const corner = i => [i % cols * pitch + inset, Math.floor(i / cols) * pitch + inset];
  return {
    middle: i => corner(i).map(v => v + dot / 2),
    /** The first `n` dots. One dot, repeated over two rectangles, so a field
     *  costs the same to draw whatever it holds. */
    fill(c, n, ink) {
      const tile = document.createElement('canvas');
      tile.width = tile.height = pitch;
      const t = tile.getContext('2d');
      t.fillStyle = ink;
      t.fillRect(inset, inset, dot, dot);
      c.fillStyle = c.createPattern(tile, 'repeat');
      c.globalAlpha = .5;
      const full = Math.floor(n / cols) * pitch;
      c.fillRect(0, 0, cols * pitch, full);
      c.fillRect(0, full, n % cols * pitch, pitch);
      c.globalAlpha = 1;
    },
    /** A square on dot `i`, `edge` wider on every side. */
    square(c, i, edge = 0) {
      const [x, y] = corner(i), side = dot + 2 * (over + edge);
      c.fillRect(x - over - edge, y - over - edge, side, side);
    },
  };
}

/** Lit squares on dots `at`, each cut out of what is behind it. */
function light(c, g, at, edge, ink, paper) {
  c.fillStyle = paper;
  for (const i of at) g.square(c, i, edge);
  c.fillStyle = ink;
  for (const i of at) g.square(c, i);
}

/** The big field: one run on `canvas`, and in `list` its wins' attempt numbers,
 *  each joined to its dot by a line. */
export class Field {
  #frame = 0;

  constructor(run, canvas, list, caption) {
    Object.assign(this, { run, canvas, list, caption });
  }

  /** Lay it out for the room there is now, and draw it finished. */
  lay() {
    cancelAnimationFrame(this.#frame);
    const { run, canvas, list } = this, scale = devicePixelRatio || 1, px = v => Math.round(v * scale);
    const small = narrow.matches, width = canvas.parentElement.clientWidth;
    const room = width - (small ? 0 : 190) - 12, left = 6, top = 8;
    // As many dots as fit without sitting closer than 5 px, in a field about 330
    // px deep (or as deep as it is wide, on a phone) at the expected attempts.
    const depth = small ? room * 1.15 : Math.max(room / 2, 330);
    const pitch = per => Math.floor(Math.sqrt(room * depth / (run.k * per)) * scale);
    const per = [1024, 512, 256].find(n => pitch(n) >= 5 * scale) ?? 256;
    const step = Math.max(2, pitch(per)), cols = Math.max(1, Math.floor(room * scale / step));
    const d = dots(run, per), g = grid(cols, step, step * (small ? 1.5 : 1.9));
    const rows = Math.floor(Math.max(d.count - 1, d.expected) / cols) + 1;
    const height = Math.max(px(top * 2) + rows * step, small ? 0 : px((run.k + 1) * LINE + 8));

    // The labels, in order down the field, pushed apart where they would touch.
    const labels = [...d.wins.map((dot, win) => ({ dot, win })), { dot: d.expected }]
      .sort((a, b) => a.dot - b.dot)
      .map(label => {
        const [x, y] = g.middle(label.dot);
        return { ...label, x: x / scale + left, y: y / scale + top };
      });
    let edge = -LINE / 2;
    for (const l of labels) l.at = edge = Math.max(l.y, edge + LINE);
    edge = height / scale + LINE / 2;
    for (const l of labels.toReversed()) l.at = edge = Math.min(l.at, edge - LINE);
    list.replaceChildren(...labels.map(l => {
      const li = l.item = document.createElement('li');
      const expected = l.win == null;
      li.textContent = expected ? `expected for ${run.k}`
        : `${count(run.wins[l.win])}  ${String(l.win + 1).padStart(2)}`;
      li.classList.toggle('expected', expected);
      li.style.setProperty('top', `${(small ? l.y : l.at) - LINE / 2}px`);
      // On a phone there is room for one label only, beside its square.
      if (small) li.style.setProperty('left', `${l.x > width - 140 ? l.x - 132 : l.x + 9}px`);
      return li;
    }));

    this.caption.textContent =
      `1 dot = ${count(d.perDot)} attempts, left to right, top to bottom`;
    this.laid = {
      d, g, labels, scale, small, left: px(left), top: px(top), end: px(left) + cols * step,
      c: sheet(canvas, Math.floor(width * scale), Math.ceil(height), scale),
      ink: colour('--ink'), dim: colour('--dim'), line: colour('--line'), paper: colour('--bg'),
    };
    this.#draw(1);
  }

  /** Fill it once, from the first attempt to the last. */
  play() {
    cancelAnimationFrame(this.#frame);
    if (still.matches) return;
    let start;
    const step = now => {
      start ??= now;
      const done = still.matches ? 1 : Math.min(1, (now - start) / FILL_MS);
      this.#draw(done);
      if (done < 1) this.#frame = requestAnimationFrame(step);
    };
    this.#draw(0);
    this.#frame = requestAnimationFrame(step);
  }

  #draw(done) {
    const { d, g, labels, scale, small, left, top, end, c, ink, dim, line, paper } = this.laid;
    const n = Math.floor(d.count * done), won = d.wins.filter(dot => dot < n);
    const thin = Math.max(1, Math.round(scale)), row = y => Math.round(y * scale) + (thin % 2) / 2;
    c.setTransform(1, 0, 0, 1, 0, 0);
    c.clearRect(0, 0, c.canvas.width, c.canvas.height);
    c.translate(left, top);
    g.fill(c, n, ink);
    c.setTransform(1, 0, 0, 1, 0, 0);
    c.lineWidth = thin;
    for (const l of labels) {
      const expected = l.win == null, shown = expected || l.dot < n;
      l.item.hidden = !shown;
      if (small || !shown) continue;
      c.strokeStyle = expected ? dim : line;
      c.setLineDash(expected ? [3 * scale, 3 * scale] : []);
      c.beginPath();
      c.moveTo(Math.round(l.x * scale), row(l.y));
      c.lineTo(end, row(l.y));
      c.lineTo(end + Math.round(20 * scale), row(l.at));
      c.stroke();
    }
    c.translate(left, top);
    c.fillStyle = dim;
    g.square(c, d.expected);
    c.fillStyle = paper;
    g.square(c, d.expected, -thin);
    light(c, g, won, Math.round(2 * scale), ink, paper);
  }
}

/** A run small, for a list of them at one scale: its height is attempts ÷
 *  expected, `tallest` is the most in the list, and the dashed line is at 1. */
export function small(run, canvas, tallest) {
  const scale = devicePixelRatio || 1, width = Math.floor(canvas.parentElement.clientWidth * scale);
  if (!width) return;
  const d = dots(run, 64), step = Math.max(2, Math.floor(Math.sqrt(width * width * .62 / (run.k * 64))));
  const cols = Math.max(1, Math.floor(width / step)), g = grid(cols, step, step * 1.05);
  const edge = Math.round(2 * scale), line = Math.round(run.k * 64 / cols * step) + edge;
  const thin = Math.max(1, Math.round(scale));
  const height = Math.ceil(tallest * run.k * 64 / cols) * step + 2 * edge;
  const c = sheet(canvas, width, height, scale), ink = colour('--ink'), paper = colour('--bg');
  c.translate(0, edge);
  g.fill(c, d.count, ink);
  // The line goes behind the wins, so that it never hides one.
  c.fillStyle = paper;
  c.fillRect(0, line - edge - 2 * thin, width, 5 * thin);
  c.fillStyle = ink;
  for (let x = 0; x < width; x += 6 * thin) c.fillRect(x, line - edge, 3 * thin, thin);
  light(c, g, d.wins, thin, ink, paper);
}
