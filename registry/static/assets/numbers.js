// The number rules of the new home page: a board's JSON goes in, its ranked runs
// come out with every figure the page shows. No page code in here, so
// test/numbers.test.mjs can check the rules against saved rows.

// The Goldilocks prime. A ZK attempt number is five digits in this base, lowest
// first.
const P = 2n ** 64n - 2n ** 32n + 1n;

// Multiply-accumulates in one AI attempt, by statement. A ZK attempt is one hash.
const MACS = { 'dense-peak': 2 ** 21, 'canonical-moe': 2 ** 16, dense: 2 ** 16 };

// The runs we sent, by our own logs: the JSON doesn't say who sent a run, so one
// that isn't listed here isn't counted as ours.
const OURS = { zk: [5, 6, 7, 8, 9], ai: [10, 11, 12, 13, 14, 15] };

// Attempts are read off the last winning number, which is only right for a client
// that counts up from 0. The server doesn't check that, and a sender can put the
// numbers anywhere. Past this many times the expected attempts we take them for
// something other than a count: with 16 wins, luck gets there less than once in
// a trillion runs.
const MOST = 4;

// What a card draws mining ZK, in watts: its own board power, the host's left out.
const WATTS = new Map([
  // docs/writeups/2026-11-13-which-puzzle-should-this-card-mine.md, "Does it pay?"
  ['RTX 5090', 476], ['RTX 4090', 450], ['RTX 3090', 308],
  // bench-results/gpu/2026-11-15-h100/README.md, "Power"
  ['H100 NVL', 309],
]);

/** What electricity costs until the reader says otherwise, in cents a kWh: the
 *  U.S. residential average for August 2026, EIA Electric Power Monthly, table
 *  5.6.A, as in the write-up. */
export const TARIFF = 18.16;

/** The JSON, with each challenge as its own digits: it is a 64-bit number, and
 *  `JSON.parse` would round it. */
export const parse = text => JSON.parse(text.replace(/"nonce":\s*(\d+)/g, '"nonce":"$1"'));

/** The ranked runs of one board (`zk` or `ai`), in rank order. `reward` is the
 *  miner's NOCK for a block, or null when it isn't known. */
export const board = (track, text, reward = null) =>
  parse(text).filter(row => row.rank != null).map(row => run(track, row, reward));

function run(track, row, reward) {
  const zk = track === 'zk';
  const wins = zk
    ? row.win_nonces.map(digits => Number(digits.reduceRight((n, d) => n * P + BigInt(d), 0n)))
    : row.win_extranonces;
  const perWin = row.expected_attempts_per_win;
  const expected = row.k * perWin;
  const work = zk ? 1 : MACS[row.statement] ?? MACS.dense;
  const seconds = row.server_window_ms / 1000;
  const counted = wins.at(-1) + 1;
  const attempts = counted <= MOST * expected ? counted : null;
  // The API rounds its rate to four figures. Ours is the same sum unrounded, and
  // if the two ever disagree by more than that, the server is right.
  const served = zk ? row.verified_zk_hashes_per_sec_lb : row.verified_mac_per_sec_lb;
  const summed = expected * work / seconds;
  const agrees = Math.abs(summed / served - 1) <= 0.001;
  const nock = row.est_nock_per_day ?? null;
  return {
    track, id: row.id, rank: row.rank, k: row.k,
    machine: machine(row.hardware),
    statement: zk ? null : row.statement ?? 'dense',
    challenge: row.nonce,
    accepted: row.submitted_at_ms,
    unit: zk ? 'hashes/s' : 'MAC/s',
    perWin, expected, work, seconds, wins, attempts,
    rate: agrees ? summed : served,
    /** The sum behind `rate`, for a reader to redo. */
    sum: agrees
      ? `${row.k} × ${count(perWin)}${zk ? '' : ` × ${count(work)} MAC`} ÷ ${seconds.toFixed(3)} s`
      : null,
    /** Attempts ÷ time, in the rate's unit. */
    tried: attempts && attempts * work / seconds,
    /** Attempts ÷ expected: over 1 is an unlucky run. */
    luck: attempts && attempts / expected,
    spread: row.sigma_frac,
    nock, usd: row.est_usd_per_day ?? null,
    days: reward && nock ? reward / nock : null,
    ours: OURS[track].includes(row.id),
  };
}

/** A hardware string, split the way tock writes it: "<GPU> · host <CPU> /
 *  <threads>c / <memory> / …", or the same from <CPU> on. It is whatever the
 *  sender typed, so every part is text to show and nothing else. */
export function machine(text) {
  const raw = String(text ?? '');
  const [device, host] = raw.split(' · host ');
  const [cpu, threads, memory] = (host ?? device).split(' / ');
  const chip = cpu.replace(/\((R|TM)\)/g, '').replace(/\s+\d+-Cores?( Processor)?$/i, '').trim();
  const cores = /^\d+c$/.test(threads ?? '') &&
    threads.replace('c', /^Apple/.test(chip) ? ' cores' : ' threads');
  const name = host == null
    ? chip.replace(/^AMD Ryzen /, '')
    : device.replace(/^NVIDIA (GeForce )?/, '').replace(/ \d+GB$/, '').trim();
  return {
    raw,
    name: name || 'unnamed',
    detail: (host == null ? [cores, memory] : [chip, cores]).filter(Boolean).join(', '),
  };
}

/** What a tab and a link preview call a run. The server writes the same one into
 *  /zk/7 and /ai/12 (`Run::title` in site.rs), and test/run-titles.json holds both
 *  to it. A title is plain text, so it leaves out the characters that can't be seen:
 *  some of them reverse the reading order. */
export const title = run => `${run.machine.name.replace(UNSEEN, '')}, ${rate(run.rate)} ${run.unit}: ` +
  `nockmark ${run.track} run ${run.id}`;
const UNSEEN = /[\p{Cc}\u{ad}\u{61c}\u{200b}-\u{200f}\u{2028}-\u{202e}\u{2060}-\u{206f}\u{feff}]/gu;

/** The unranked rows of a board's JSON. */
export const unranked = text => parse(text).filter(row => row.rank == null).length;

/** Runs pooled by the name of their hardware, fastest first: all the work
 *  credited over all the time it took. AI runs are pooled by statement too, as
 *  one machine's kernels run at very different rates. */
export function pools(runs) {
  const named = new Map();
  for (const r of runs) {
    const key = `${r.statement} ${r.machine.name}`;
    if (!named.has(key)) named.set(key, []);
    named.get(key).push(r);
  }
  return [...named.values()].map(runs => {
    const total = of => runs.reduce((sum, r) => sum + of(r), 0);
    // Work and earnings are both a rate × time, so each run counts by its time.
    const pooled = of => runs.some(r => of(r) == null)
      ? null : total(r => of(r) * r.seconds) / total(r => r.seconds);
    const [{ track, unit, statement, machine: { name } }] = runs;
    return {
      track, unit, statement, name, runs,
      rate: pooled(r => r.rate), nock: pooled(r => r.nock), usd: pooled(r => r.usd),
      spread: 1 / Math.sqrt(total(r => r.k)),
    };
  }).sort((a, b) => b.rate - a.rate);
}

/** Every machine once, the best paid first: its pooled ZK runs, and its AI runs
 *  on the kernel it is fastest with. */
export function machines(zk, ai) {
  const named = new Map();
  for (const pool of [...pools(zk), ...pools(ai)]) {
    const { name, track } = pool;
    if (!named.has(name)) named.set(name, { name, zk: null, ai: null, watts: WATTS.get(name) ?? null });
    named.get(name)[track] ??= pool;
  }
  const best = m => Math.max(m.zk?.nock ?? 0, m.ai?.nock ?? 0);
  return [...named.values()].sort((a, b) => best(b) - best(a));
}

/** The run the page opens on: the fastest ZK machine's, and of its runs the one
 *  closest to average luck, so never just its luckiest. An AI machine's when
 *  there is no ZK run to draw. */
export function opening(zk, ai) {
  const drawn = [zk, ai].map(runs => runs.filter(r => r.luck)).find(runs => runs.length) ?? [];
  const [fastest] = pools(drawn);
  return fastest?.runs.sort((a, b) => Math.abs(a.luck - 1) - Math.abs(b.luck - 1))[0] ?? null;
}

/** What the page uses of `/economics`. A figure that isn't there is null. */
export function economics(text) {
  const e = JSON.parse(text);
  const read = (name, age) => ({ value: e[name] ?? null, age: e[age] ?? null });
  const all = {
    zk: read('difficulty', 'difficulty_age_secs'),
    ai: read('ai_difficulty_mac_equiv_per_block', 'ai_difficulty_age_secs'),
    reward: read('block_reward_nock', 'block_reward_age_secs'),
    price: read('nock_usd', 'nock_usd_age_secs'),
  };
  const ages = Object.values(all).filter(f => f.value != null).map(f => f.age);
  return {
    ...Object.fromEntries(Object.entries(all).map(([name, f]) => [name, f.value])),
    /** Seconds since the oldest of them was read, or null when one doesn't say. */
    age: ages.length && !ages.includes(null) ? Math.max(...ages) : null,
  };
}

/** One second of each machine's kernels as dots, where a dot is the same share of
 *  a block in both puzzles, a round number of hashes, and the fastest gets `most`
 *  of them or fewer. Without both difficulties the AI ones can't be compared, and
 *  have none. */
export function second(machines, economy, most) {
  const macs = economy?.ai && economy.zk ? economy.ai / economy.zk : null; // to one hash
  const each = track => machines.map(m => m[track]).filter(Boolean).sort((a, b) => b.rate - a.rate);
  const zk = each('zk').map(pool => ({ ...pool, hashes: pool.rate }));
  const ai = each('ai').map(pool => ({ ...pool, hashes: macs && pool.rate / macs }));
  const hashes = roundUp(Math.max(1, ...[...zk, ...ai].map(pool => pool.hashes ?? 0)) / most);
  const count = pool => ({ ...pool, dots: pool.hashes == null ? null : Math.floor(pool.hashes / hashes) });
  return { hashes, macs: macs && hashes * macs, zk: zk.map(count), ai: ai.map(count) };
}

/** What `watts` cost in a day at `cents` a kWh, in dollars. */
export const electricity = (watts, cents) =>
  watts != null && cents >= 0 ? watts * 24 / 1000 * cents / 100 : null;

/** Readings, `[unix seconds, value]`, as one entry for each UTC day from the first
 *  to the last, or over all the days of `within`. A day without a reading has no
 *  median. */
export function daily(points, within = points) {
  if (!points.length) return [];
  const days = new Map();
  for (const [at, value] of points) {
    const day = Math.floor(at / 86400);
    if (!days.has(day)) days.set(day, []);
    days.get(day).push(value);
  }
  const all = within.map(([at]) => Math.floor(at / 86400));
  const first = Math.min(...all), last = Math.max(...all);
  return Array.from({ length: last - first + 1 }, (_, i) => {
    const values = (days.get(first + i) ?? []).sort((a, b) => a - b), half = values.length >> 1;
    return {
      start: (first + i) * 86400e3,
      readings: values.length,
      median: values.length ? (values[half] + values.at(-half - 1)) / 2 : null,
    };
  });
}

/** The days of AI readings it takes to draw them. Under two weeks they would be a
 *  few columns at one edge, and say nothing that today's figure doesn't. */
const ENOUGH = 14;

/** Both puzzles' readings by day, over the same days, so that one chart can stand
 *  under the other. Null is one that didn't load; AI's are empty until there are
 *  `ENOUGH`. */
export function difficulties(zk, ai) {
  const drawn = ai && (daily(ai).filter(d => d.readings).length >= ENOUGH ? ai : []);
  const both = [...zk ?? [], ...drawn ?? []];
  return { zk: zk && daily(zk, both), ai: drawn && daily(drawn, both) };
}

/** The first of 1, 2, 5, 10, 20, 50 and so on that is `v` or more: what one dot
 *  stands for is always a round number. */
export function roundUp(v) {
  const power = 10 ** Math.floor(Math.log10(v));
  return [1, 2, 5, 10].map(n => n * power).find(n => n >= v);
}

/** A run as dots, `perExpected` of them for each win it was expected to have. A
 *  dot is the same number of attempts all through a field: the first holds
 *  attempts 0 to `perDot` - 1. `wins` and `expected` are the dots where each win
 *  and the last expected attempt fall. */
export function dots(run, perExpected) {
  const perDot = run.perWin / perExpected, dot = attempt => Math.floor(attempt / perDot);
  return {
    perDot,
    count: run.attempts ? dot(run.attempts - 1) + 1 : 0,
    wins: run.attempts ? run.wins.map(dot) : [],
    expected: dot(run.expected - 1),
  };
}

// ---- how a number is written. A missing one is a dash, never a zero.

const NONE = '–';
const grouped = (v, places = 0) =>
  v.toLocaleString('en-GB', { minimumFractionDigits: places, maximumFractionDigits: places });

/** A whole number: 1,073,741,824. */
export const count = v => grouped(Math.round(v));

/** A length of time on the server's clock, to a tenth of a second. */
export const clock = v => grouped(v, 1);

/** Three figures, rounded to nearest: 17.3M. */
export function rate(v) {
  if (v == null) return NONE;
  const r = Number(v.toPrecision(3));
  const [size, letter] = [[1e18, 'E'], [1e15, 'P'], [1e12, 'T'], [1e9, 'B'], [1e6, 'M'], [1e3, 'k']]
    .find(([size]) => r >= size) ?? [1, ''];
  return (r / size).toPrecision(3) + letter;
}

/** NOCK a day runs from tens to a few millionths, and is never shown as 0. */
export function nock(v) {
  if (v == null) return NONE;
  if (v >= 99.95) return count(v);
  return v >= 1 ? v.toPrecision(3) : v.toLocaleString('en-GB', { maximumSignificantDigits: 2 });
}

/** Dollars a day, without the sign: its label has it. */
export const usd = v =>
  v == null ? NONE : v < 0.001 ? '<0.001' : v < 0.1 ? v.toFixed(3) : grouped(v, 2);

/** Dollars that can be none at all, or less than none: −1.85. */
export const balance = v =>
  v == null ? NONE : grouped(Math.round(v * 100) / 100 || 0, 2).replace('-', '−');

/** A number past the letters `rate` has: 7.23×10²¹. */
export function power(v) {
  if (v == null) return NONE;
  const [figures, exponent] = v.toExponential(2).split('e+');
  return `${figures}×10${[...exponent].map(digit => '⁰¹²³⁴⁵⁶⁷⁸⁹'[digit]).join('')}`;
}

/** What `roundUp` gives, in words from a million up: 2,000, or 1 trillion. */
export function words(v) {
  const [size, name] = [[1e15, 'quadrillion'], [1e12, 'trillion'], [1e9, 'billion'], [1e6, 'million']]
    .find(([size]) => v >= size) ?? [1];
  return name ? `${count(v / size)} ${name}` : count(v);
}

/** How long a number of days is, in the unit a reader would use. */
export function wait(days) {
  if (days == null) return NONE;
  const years = days / 365.25;
  if (days < 1 / 12) return `${count(Math.max(1, days * 1440))} min`;
  if (days < 2) return `${count(days * 24)} hours`;
  if (days < 730) return `${count(days)} days`;
  if (years < 20) return `${Number(years.toFixed(1))} years`;
  if (years < 100) return `${count(years)} years`;
  const two = v => Number(v.toPrecision(2)).toLocaleString('en-GB');
  return years < 1e6 ? `${two(years)} years` : `${two(years / 1e6)} million years`;
}

/** The day a run was accepted, in UTC. */
export const day = ms => new Date(ms).toLocaleDateString('en-GB',
  { day: 'numeric', month: 'short', year: 'numeric', timeZone: 'UTC' });

/** The month a day is in, short: dec. */
export const month = ms =>
  new Date(ms).toLocaleDateString('en-GB', { month: 'short', timeZone: 'UTC' }).toLowerCase();

/** One standard deviation of luck over `runs`, or pools of them: ±25% for 16 wins. */
export function spread(runs) {
  const all = runs.map(r => Math.round(r.spread * 100)), low = Math.min(...all), high = Math.max(...all);
  return `±${low === high ? low : `${low} to ${high}`}%`;
}
