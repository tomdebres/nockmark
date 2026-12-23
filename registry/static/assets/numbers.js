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

/** The run the page opens on: the fastest ZK machine's, all its runs pooled, and
 *  of those the one closest to average luck, so never just its luckiest. An AI
 *  machine's when there is no ZK run to draw. */
export function opening(zk, ai) {
  const drawn = [zk, ai].map(runs => runs.filter(r => r.luck)).find(runs => runs.length) ?? [];
  const machines = new Map();
  for (const r of drawn) {
    // An AI machine is one per statement: its kernels run at very different rates.
    const key = `${r.statement} ${r.machine.name}`;
    machines.set(key, [...machines.get(key) ?? [], r]);
  }
  const total = (runs, of) => runs.reduce((sum, r) => sum + of(r), 0);
  const pooled = runs => total(runs, r => r.rate * r.seconds) / total(runs, r => r.seconds);
  const [fastest = []] = [...machines.values()].sort((a, b) => pooled(b) - pooled(a));
  return fastest.sort((a, b) => Math.abs(a.luck - 1) - Math.abs(b.luck - 1))[0] ?? null;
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

/** One standard deviation of luck over `runs`: ±25% for 16 wins. */
export function spread(runs) {
  const all = runs.map(r => Math.round(r.spread * 100)), low = Math.min(...all), high = Math.max(...all);
  return `±${low === high ? low : `${low} to ${high}`}%`;
}
