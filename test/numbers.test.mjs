// The home page's number rules (registry/static/assets/numbers.js), against the
// rows saved from the live registry on 13 November 2026. The expected figures
// below are worked out here from the rows' own fields, or by hand.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import path from 'node:path';

const ROOT = path.resolve(import.meta.dirname, '..');
// As a data: URL, so that Node reads the file as a module whatever its version.
const source = readFileSync(path.join(ROOT, 'registry/static/assets/numbers.js'));
const {
  TARIFF, balance, board, clock, count, daily, day, difficulties, dots, economics, electricity, machine, machines,
  month, nock, opening, parse, pools, power, rate, roundUp, second, spread, title, unranked, usd, wait,
  words,
} = await import(`data:text/javascript;base64,${source.toString('base64')}`);

const saved = track =>
  readFileSync(path.join(ROOT, `bench-results/econ/2026-11-13-snapshot/leaderboard-${track}.json`), 'utf8');
const today = readFileSync(path.join(ROOT, 'bench-results/econ/2026-11-13-snapshot/economics.json'), 'utf8');
const REWARD = 1228.8;
const zk = board('zk', saved('zk'), REWARD), ai = board('ai', saved('ai'), REWARD);
const near = (a, b) => assert.ok(Math.abs(a / b - 1) < 1e-9, `${a} is not ${b}`);
const find = (runs, id) => runs.find(r => r.id === id);

test('only ranked runs, in rank order', () => {
  assert.deepEqual(zk.map(r => [r.rank, r.id]), [[1, 7], [2, 8], [3, 6], [4, 5]]);
  assert.deepEqual(ai.map(r => [r.rank, r.id]), [[1, 12], [2, 13], [3, 14], [4, 10], [5, 15], [6, 11]]);
  assert.deepEqual(board('zk', '[]'), []);
  for (const track of ['zk', 'ai']) {
    const rows = JSON.parse(saved(track));
    assert.equal(unranked(saved(track)), rows.filter(r => r.rank == null).length);
    assert.ok(unranked(saved(track)) > 0);
  }
});

test('verified rate: expected attempts × work ÷ server time, to three figures', () => {
  assert.deepEqual(zk.map(r => rate(r.rate)), ['17.3M', '7.66M', '6.42M', '237k']);
  assert.deepEqual(ai.map(r => rate(r.rate)), ['234T', '151B', '137B', '62.2B', '31.3B', '193M']);
  for (const r of [...zk, ...ai]) {
    const row = JSON.parse(saved(r.track)).find(x => x.id === r.id && x.rank != null);
    const work = { 'dense-peak': 2097152, 'canonical-moe': 65536 }[row.statement] ?? 1;
    assert.equal(r.rate, 16 * row.expected_attempts_per_win * work / (row.server_window_ms / 1000));
    const served = row.verified_zk_hashes_per_sec_lb ?? row.verified_mac_per_sec_lb;
    assert.ok(Math.abs(r.rate / served - 1) < 0.001, `${r.track} ${r.id}`);
  }
  assert.equal(find(zk, 7).sum, '16 × 1,073,741,824 ÷ 992.119 s');
  assert.equal(find(ai, 12).sum, '16 × 4,294,967,296 × 2,097,152 MAC ÷ 617.022 s');
});

test('a sum that is off the served rate gives way to it', () => {
  const rows = parse(saved('zk'));
  const served = rate => {
    rows[0].verified_zk_hashes_per_sec_lb = rate;
    return board('zk', JSON.stringify(rows))[0];
  };
  assert.deepEqual([served(17_400_000).rate, served(17_400_000).sum], [17_400_000, null]);
  assert.equal(served(17_330_000).sum, '16 × 1,073,741,824 ÷ 992.119 s');
});

test('attempts: the last winning number + 1, and over server time beside the rate', () => {
  assert.equal(find(zk, 7).attempts, 15_526_464_515);
  assert.equal(find(ai, 12).attempts, 55_924_616_487);
  assert.deepEqual(zk.map(r => rate(r.tried)), ['15.6M', '13.9M', '5.68M', '124k']);
  assert.equal(rate(find(ai, 12).tried), '190T');
  assert.equal(find(zk, 7).expected, 17_179_869_184);
  assert.deepEqual(zk.map(r => r.luck.toFixed(3)), ['0.904', '1.812', '0.884', '0.524']);
});

test('a ZK attempt number is five digits in base p, lowest first', () => {
  const rows = parse(saved('zk')).slice(0, 1);
  rows[0].win_nonces = rows[0].win_nonces.map((n, i) => (i === 15 ? ['5', '2', '0', '0', '0'] : n));
  const [r] = board('zk', JSON.stringify(rows));
  assert.equal(r.wins[15], Number(2n * (2n ** 64n - 2n ** 32n + 1n) + 5n));
  // Nobody counted that far, so nothing is worked out from it.
  assert.deepEqual([r.attempts, r.tried, r.luck], [null, null, null]);
  assert.equal(rate(r.tried), '–');
  assert.deepEqual(dots(r, 1024).wins, []);
  assert.equal(rate(r.rate), '17.3M');
});

test('the challenge keeps every digit', () => {
  assert.equal(find(zk, 7).challenge, '5737449432989356728');
  assert.equal(find(ai, 12).challenge, '10675021785452144429');
  // What JSON.parse makes of it.
  assert.notEqual(String(JSON.parse('10675021785452144429')), '10675021785452144429');
  // The word in what a sender typed is left alone.
  const typed = JSON.stringify([{ hardware: 'x","nonce":12,"y', prover_version: '"nonce":3' }]);
  assert.deepEqual(parse(typed), JSON.parse(typed));
});

test('each win is on the dot that holds its attempt', () => {
  for (const [r, perDot, wins, total, expected] of [
    [find(zk, 7), 1_048_576,
      [427, 1217, 2152, 3357, 4599, 4666, 4712, 4905, 5902, 6859, 7422, 9212, 12441, 12551, 13374, 14807], 14808, 16383],
    [find(zk, 8), 524_288, null, null, 16383],
    [find(ai, 12), 4_194_304, null, null, 16383],
  ]) {
    const d = dots(r, 1024);
    assert.equal(d.perDot, perDot);
    assert.equal(d.expected, expected);
    if (wins) assert.deepEqual(d.wins, wins);
    if (total) assert.equal(d.count, total);
    assert.equal(d.wins.length, 16);
    r.wins.forEach((attempt, i) => {
      assert.ok(d.wins[i] * perDot <= attempt && attempt < (d.wins[i] + 1) * perDot, `win ${i + 1}`);
    });
    // The run stopped at its last win, so that is on the last dot.
    assert.equal(d.wins[15], d.count - 1);
  }
});

test('hardware is split into a name and a detail, and is only ever text', () => {
  assert.deepEqual(zk.map(r => r.machine.name), ['RTX 5090', 'RTX 4090', 'RTX 3090', 'Apple M1 Max']);
  assert.equal(find(zk, 7).machine.detail, 'AMD EPYC 7663, 112 threads');
  assert.equal(find(zk, 8).machine.detail, 'Intel Core i5-14600KF, 20 threads');
  assert.equal(find(zk, 5).machine.detail, '10 cores, 32GB');
  const typed = '<img src=x onerror=alert(1)>';
  assert.deepEqual(machine(typed), { raw: typed, name: typed, detail: '' });
  assert.equal(machine('').name, 'unnamed');
  assert.equal(machine(' · host ').name, 'unnamed');
  assert.equal(machine(null).name, 'unnamed');
});

// The server writes the same titles, from the same file: `titles` in site.rs.
test('a run’s title is the one in the list, and holds nothing unseen', () => {
  const listed = JSON.parse(readFileSync(path.join(ROOT, 'test/run-titles.json'), 'utf8'));
  for (const { track, id, hardware, rate, title: expected } of listed) {
    const unit = { zk: 'hashes/s', ai: 'MAC/s' }[track];
    assert.equal(title({ track, id, unit, rate, machine: machine(hardware) }), expected);
  }
  // The saved runs are all on it, with the titles the page gives them.
  const titles = new Set(listed.map(r => r.title));
  for (const r of [...zk, ...ai]) assert.ok(titles.has(title(r)), title(r));
});

// The server draws a run's share image by the same rules: `Field` in share.rs.
test('a run’s dots and its day are the ones in the list', () => {
  const listed = JSON.parse(readFileSync(path.join(ROOT, 'test/run-fields.json'), 'utf8'));
  for (const { per_win, wins, accepted, day: written, count, dots: won } of listed) {
    const run = { perWin: per_win, wins, attempts: wins.at(-1) + 1, expected: wins.length * per_win };
    const field = dots(run, 256);
    assert.deepEqual([field.count, field.wins, day(accepted).toLowerCase()], [count, won, written]);
  }
  // The saved runs are all on it.
  for (const r of [...zk, ...ai]) {
    assert.deepEqual(listed.find(l => l.run === `${r.track} ${r.id}`)?.wins, r.wins, `${r.track} ${r.id}`);
  }
});

test('the page opens on the fastest machine, on its run nearest average luck', () => {
  assert.equal(opening(zk, ai).id, 7);
  const lucky = { ...find(zk, 7), id: 70, luck: 0.4, rate: 40e6 };
  assert.equal(opening([lucky, ...zk], ai).id, 7);
  // A run with no count has nothing to draw.
  assert.equal(opening([{ ...lucky, luck: null }], ai).id, 12);
  assert.equal(opening([], []), null);
});

test('runs of one machine are pooled: all the work over all the time', () => {
  const r = find(zk, 7), slow = { ...r, id: 71, rate: r.rate / 2, nock: r.nock / 2, seconds: r.seconds * 3 };
  const [pool, ...rest] = pools([r, slow]);
  assert.equal(rest.length, 0);
  // 1 of its time at the full rate and 3 at half is 2.5 ÷ 4 of it.
  near(pool.rate, r.rate * 0.625);
  near(pool.nock, r.nock * 0.625);
  assert.equal(spread([pool]), '±18%'); // 32 wins
  // One without an estimate leaves the pool without one, not with a lower one.
  assert.equal(pools([r, { ...slow, nock: null }])[0].nock, null);
  // The 5090's two AI kernels are not one machine's rate.
  assert.deepEqual(pools(ai).filter(p => p.name === 'RTX 5090').map(p => [p.statement, rate(p.rate)]),
    [['dense-peak', '234T'], ['canonical-moe', '151B']]);
});

test('every machine once, the best paid first, with its fastest AI kernel', () => {
  assert.deepEqual(machines(zk, ai).map(m => [m.name, m.zk && rate(m.zk.rate), m.ai && rate(m.ai.rate), m.watts]), [
    ['RTX 5090', '17.3M', '234T', 476],
    ['RTX 4090', '7.66M', '137B', 450],
    ['RTX 3090', '6.42M', '62.2B', 308],
    ['Apple M1 Max', '237k', '193M', null],
    ['Threadripper PRO 5995WX', null, '31.3B', null],
  ]);
  const earned = machines(zk, ai).find(m => m.name === 'RTX 5090');
  near(earned.zk.nock, find(zk, 7).nock);
  near(earned.ai.nock, find(ai, 12).nock);
  // A name a sender chose is only ever looked up as a name.
  const [odd] = machines([{ ...find(zk, 7), machine: machine('constructor') }], []);
  assert.deepEqual([odd.name, odd.watts], ['constructor', null]);
  assert.deepEqual(machines([], []), []);
});

test('watts and the tariff are the ones we published, and give its electricity', () => {
  const read = file => readFileSync(path.join(ROOT, file), 'utf8').replace(/\s+/g, ' ');
  const writeUp = read('docs/writeups/2026-11-13-which-puzzle-should-this-card-mine.md');
  const cost = name => balance(electricity(machines(zk, ai).find(m => m.name === name).watts, TARIFF));
  for (const m of machines(zk, ai).filter(m => m.watts)) {
    assert.match(writeUp, new RegExp(`${m.name.slice(4)} ${m.watts} W `), m.name);
    assert.match(writeUp, new RegExp(`\\| ${m.name} \\| [\\d.]+ \\| ${cost(m.name)} \\|`), m.name);
  }
  assert.deepEqual(['RTX 5090', 'RTX 4090', 'RTX 3090'].map(cost), ['2.07', '1.96', '1.34']);
  assert.ok(writeUp.includes(`${TARIFF} ¢/kWh`));
  const [h100] = machines([{ ...find(zk, 7), machine: machine('NVIDIA H100 NVL 94GB · host x') }], []);
  assert.ok(read('bench-results/gpu/2026-11-15-h100/README.md').includes(`drew ${h100.watts} W on average`));
});

test('electricity, and what is left after it', () => {
  assert.equal(electricity(500, 10), 1.2); // 12 kWh a day at 10 cents
  assert.equal(balance(electricity(476, 0)), '0.00');
  // No watts, or no price: a dash, never a zero.
  assert.deepEqual([[null, 18], [476, NaN], [476, -1]].map(([w, c]) => balance(electricity(w, c))), ['–', '–', '–']);
  assert.deepEqual([-1.8527, 12.345, -0.001, 1234.5].map(balance), ['−1.85', '12.35', '0.00', '1,234.50']);
});

test('one second: a dot is the same share of a block in both puzzles', () => {
  const e = economics(today), all = machines(zk, ai);
  const s = second(all, e, 10000);
  assert.equal(s.hashes, 2000);
  near(s.hashes / e.zk, s.macs / e.ai);
  // 17,325,319.6 ÷ 2,000 and so on, a part of a dot left out.
  assert.deepEqual(s.zk.map(p => [p.name, p.dots]),
    [['RTX 5090', 8658], ['RTX 4090', 3829], ['RTX 3090', 3211], ['Apple M1 Max', 118]]);
  // A dot is 71.6B MAC: the 4090's 137B is 1.9 of them, the 3090's 62.2B under one.
  assert.equal(rate(s.macs), '71.6B');
  assert.deepEqual(s.ai.map(p => [p.name, p.dots]), [['RTX 5090', 3262], ['RTX 4090', 1],
    ['RTX 3090', 0], ['Threadripper PRO 5995WX', 0], ['Apple M1 Max', 0]]);
  // Fewer, larger dots on a phone.
  assert.equal(second(all, e, 2000).hashes, 10000);
  // Without both difficulties nothing says what an AI dot would be.
  for (const none of [null, { ...e, ai: null }, { ...e, zk: null }]) {
    const alone = second(all, none, 10000);
    assert.equal(alone.macs, null);
    assert.equal(alone.zk[0].dots, 8658);
    assert.ok(alone.ai.every(p => p.dots === null));
  }
});

test('today’s figures, and how old the oldest is', () => {
  assert.deepEqual(economics(today),
    { zk: 93723275046539.73, ai: 3.3545904442982526e21, reward: 1228.8, price: 0.01221682, age: 410 });
  const e = JSON.parse(today), age = change => economics(JSON.stringify({ ...e, ...change })).age;
  assert.equal(age({ nock_usd_age_secs: 7200 }), 7200);
  // A price that didn’t load has no age to count; one that doesn’t say its age might be any.
  assert.equal(age({ nock_usd: undefined, nock_usd_age_secs: undefined }), 410);
  assert.equal(age({ nock_usd_age_secs: undefined }), null);
  assert.deepEqual(economics('{}'), { zk: null, ai: null, reward: null, price: null, age: null });
});

test('difficulty by day: the median of its readings, and days without one kept', () => {
  const at = (day, hour) => Date.UTC(2026, 9, day, hour) / 1000;
  assert.deepEqual(daily([[at(1, 0), 5], [at(1, 23), 1], [at(1, 12), 3], [at(4, 6), 10], [at(4, 7), 2]]), [
    { start: Date.UTC(2026, 9, 1), readings: 3, median: 3 },
    { start: Date.UTC(2026, 9, 2), readings: 0, median: null },
    { start: Date.UTC(2026, 9, 3), readings: 0, median: null },
    { start: Date.UTC(2026, 9, 4), readings: 2, median: 6 },
  ]);
  assert.deepEqual(daily([]), []);
  // Over the days of a longer series, the ones around it are days without a reading.
  const over = daily([[at(2, 9), 7]], [[at(1, 23), 1], [at(2, 1), 1], [at(4, 0), 1]]);
  assert.deepEqual(over.map(d => [new Date(d.start).getUTCDate(), d.median]), [[1, null], [2, 7], [3, null], [4, null]]);
  assert.deepEqual(daily([], [[at(1, 0), 5]]), []);
  assert.equal(month(Date.UTC(2026, 11, 1)), 'dec');
});

test('both difficulties: the same days for each, and ai only from 14 days of readings', () => {
  const readings = (days, value) => days.map(d => [Date.UTC(2026, 9, d, 12) / 1000, value]);
  const from = (first, count) => Array.from({ length: count }, (_, i) => first + i);
  const medians = days => days.map(d => d.median);
  const zk = readings(from(1, 20), 5);

  // Two weeks with a gap in it: 14 days read, on 3 to 17 October without the 10th.
  const enough = readings(from(3, 15).filter(d => d !== 10), 9), both = difficulties(zk, enough);
  assert.deepEqual(medians(both.zk), Array(20).fill(5));
  assert.deepEqual(medians(both.ai), from(1, 20).map(d => d < 3 || d > 17 || d === 10 ? null : 9));
  assert.deepEqual(both.zk.map(d => d.start), both.ai.map(d => d.start));

  // A day short, however many readings: none are drawn, and zk is as if there were none.
  const short = [...enough.slice(1), ...enough.slice(1)];
  for (const few of [short, []]) assert.deepEqual(difficulties(zk, few), { zk: daily(zk), ai: [] });
  // Days that only ai has are gaps in zk.
  assert.deepEqual(medians(difficulties(zk.slice(4), enough).zk).slice(0, 3), [null, null, 5]);

  // One that didn’t load doesn’t take the other with it.
  assert.deepEqual(difficulties(zk, null), { zk: daily(zk), ai: null });
  assert.deepEqual(difficulties(null, enough), { zk: null, ai: daily(enough) });
  assert.deepEqual(difficulties(null, null), { zk: null, ai: null });
  assert.deepEqual(difficulties([], enough), { zk: [], ai: daily(enough) });
});

test('our own runs are the ones on the list', () => {
  assert.ok([...zk, ...ai].every(r => r.ours));
  const rows = parse(saved('ai')).slice(0, 1).map(row => ({ ...row, id: 16 }));
  assert.equal(board('ai', JSON.stringify(rows))[0].ours, false);
});

test('earnings and the wait for a block', () => {
  assert.deepEqual(zk.map(r => nock(r.nock)), ['19.6', '8.68', '7.28', '0.27']);
  assert.deepEqual(zk.map(r => usd(r.usd)), ['0.24', '0.11', '0.089', '0.003']);
  assert.deepEqual(zk.map(r => wait(r.days)), ['63 days', '142 days', '169 days', '12.5 years']);
  assert.equal(nock(find(ai, 11).nock), '0.0000061');
  assert.equal(usd(find(ai, 11).usd), '<0.001');
  assert.equal(wait(find(ai, 11).days), '550,000 years');
  // No price, or no reward: a dash, never a zero.
  const [bare] = board('zk', JSON.stringify([{ ...parse(saved('zk'))[0], est_nock_per_day: undefined, est_usd_per_day: undefined }]));
  assert.deepEqual([nock(bare.nock), usd(bare.usd), wait(bare.days)], ['–', '–', '–']);
});

test('rounding is to nearest, and carries into the next letter', () => {
  assert.deepEqual([999.4, 999.6, 999_499, 999_500, 1e6, 12_345, 1.004e15].map(rate),
    ['999', '1.00k', '999k', '1.00M', '1.00M', '12.3k', '1.00P']);
  assert.deepEqual([99.94, 99.96, 1234.5].map(nock), ['99.9', '100', '1,235']);
  assert.deepEqual([0.02, 0.5, 1.9, 2, 729, 731, 36_600, 4.4e8].map(wait),
    ['29 min', '12 hours', '46 hours', '2 days', '729 days', '2 years', '100 years', '1.2 million years']);
  assert.deepEqual([0.9, 1, 1.1, 1732, 2000, 2001, 5001].map(roundUp), [1, 1, 2, 2000, 2000, 5000, 10000]);
  assert.deepEqual([2000, 1e6, 5e9, 1e12, 2e13].map(words),
    ['2,000', '1 million', '5 billion', '1 trillion', '20 trillion']);
  assert.deepEqual([7.225039088157556e21, 9.999e19, null].map(power), ['7.23×10²¹', '1.00×10²⁰', '–']);
  assert.equal(count(17_179_869_184), '17,179,869,184');
  assert.equal(clock(1121.567), '1,121.6');
  assert.equal(day(find(zk, 7).accepted), '13 Nov 2026');
  assert.equal(spread(zk), '±25%');
  assert.equal(spread([{ spread: 0.5 }, { spread: 0.25 }]), '±25 to 50%');
});
