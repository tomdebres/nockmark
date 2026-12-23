// The new home page: one run as a field, one second of each machine, both boards,
// and what the hardware earns. Its method and submit sections are in index.html.
import {
  TARIFF, balance, board, clock, count, day, difficulties, economics, electricity, machines, month, nock,
  opening, power, rate, second, spread, title, unranked, usd, wait, words,
} from '/assets/numbers.js';
import { Field, columns, narrow, over, plain, small } from '/assets/field.js';

/** An element. Children go in as text nodes, never as HTML, which is what keeps
 *  a hardware name that a sender typed from being anything but text. */
function h(tag, attributes, ...children) {
  const el = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes ?? {})) {
    if (name.startsWith('on')) el.addEventListener(name.slice(2), value);
    else if (value !== false && value != null) el.setAttribute(name, value === true ? '' : value);
  }
  el.append(...children.flat().filter(child => child != null && child !== false));
  return el;
}
/** What a sender typed, kept from turning the text around it: a name can hold
 *  characters that reverse the reading order. */
const typed = text => h('bdi', null, text);
const button = (text, onclick) => h('button', { type: 'button', onclick }, text);
/** A section's heading, with notes beside its name. */
const heading = (name, ...notes) => h('h2', { tabindex: -1 }, name,
  notes.map(note => note && h('span', null, note)));
const section = id => document.getElementById(id);
/** A button that loads something again, then moves to the section it is in. */
const retry = (id, again) => h('p', null, button('try again', async () => {
  await again();
  section(id).querySelector('h2').focus({ preventScroll: true });
}));

const TRACKS = { zk: 'runs', ai: 'ai' }; // each board, and its section in index.html
const boards = {}; // each board's runs, or null when they didn't load
const older = {}; // how many unranked runs each board's JSON has
const fields = {}; // the small fields each board shows
let economy; // today's difficulties, reward and price, null when they didn't load
let pooled = []; // every machine on the boards, its runs pooled
let current; // the run at the top of the page, and its field
const top = section('run');

// ---- the run at the top

const address = r => `/${r.track}/${r.id}`;
const HOME = 'nockmark: nockchain mining benchmarks'; // as in site.rs

/** The run the address asks for, or the opening one when it asks for none or for
 *  one that isn't here: `missing` says what became of that. */
function asked() {
  const [, track, id] = location.pathname.match(/^\/(zk|ai)\/(\d+)$/) ?? [];
  const run = boards[track]?.find(r => r.id === Number(id));
  return run ? { run } : {
    run: opening(boards.zk ?? [], boards.ai ?? []),
    missing: track && `${track} run ${id} ${boards[track] ? 'isn’t ranked' : 'didn’t load'}`,
  };
}

function show({ run, missing }, { play = false, focus = false } = {}) {
  if (economy === undefined) return; // still loading: `load` shows it once it can
  // A tab, a bookmark and the browser's own share button read these.
  document.title = run && location.pathname === address(run) ? title(run) : HOME;
  const canonical = document.querySelector('link[rel="canonical"]');
  canonical.href = new URL(location.pathname, canonical.href);
  top.hidden = !run;
  if (!run) { current = null; return; }
  if (run !== current?.run || missing || top.querySelector('.missing')) draw(run, missing);
  if (play) current.field.play();
  if (focus) top.querySelector('h2').focus({ preventScroll: true });
  for (const a of document.querySelectorAll('.fields a')) {
    if (a.pathname === address(run)) a.setAttribute('aria-current', 'true');
    else a.removeAttribute('aria-current');
  }
}

function draw(run, missing) {
  const canvas = h('canvas', {
    role: 'img',
    'aria-label': run.attempts &&
      `${run.k} wins in ${count(run.attempts)} attempts, drawn in the order they were tried. ` +
      `Expected: ${count(run.expected)}. The wins are in the table below.`,
  });
  const list = h('ol', { 'aria-hidden': 'true' }), caption = h('span');
  const field = new Field(run, canvas, list, caption);
  const figure = (label, value) => h('div', null, h('dt', null, label), h('dd', null, value));
  const line = (...parts) => h('p', { class: 'reported' }, ...parts);
  top.replaceChildren(...[
    missing && h('p', { class: 'missing' }, missing),
    h('div', { class: 'head' },
      h('div', null,
        h('h2', { tabindex: -1 }, typed(run.machine.name),
          h('span', null, `${run.track} run ${run.id}, ${run.rank} of ${boards[run.track].length}`)),
        h('p', { class: 'big' }, h('span', null, rate(run.rate)), ' ', h('span', null, run.unit)),
        h('p', { class: 'sum' }, `verified${run.sum ? ` = ${run.sum}` : ''}, luck ${spread([run])}`)),
      h('dl', { class: 'figures' },
        figure('attempts ÷ time', run.tried ? `${rate(run.tried)} ${run.unit}` : rate(run.tried)),
        figure('est. nock/day', nock(run.nock)),
        figure('est. $/day', usd(run.usd)),
        figure('est. one block every', wait(run.days)))),
    ...run.attempts ? [
      h('div', { class: 'field' }, canvas, list),
      h('div', { class: 'under' },
        h('button', { type: 'button', class: 'replay', onclick: () => field.play() }, 'replay'),
        caption,
        h('span', null, h('i', { class: 'win' }), 'win'),
        h('span', null, h('i', { class: 'expected' }), `expected for ${run.k}`),
        wins(run)),
    ] : [
      line('No field: the winning numbers are too far past the expected attempts to be a count from 0.'),
    ],
    line('hardware, reported: ', h('b', null, typed(run.machine.raw))),
    line(h('span', null, 'challenge: ', h('b', null, run.challenge)), ' ',
      h('span', null, 'accepted: ', h('b', null, day(run.accepted)))),
  ].filter(Boolean));
  current = { run, field: { play() {}, lay() {} } };
  if (run.attempts) (current.field = field).lay();
}

/** What the field shows, as a table. */
const wins = run => h('details', null,
  h('summary', null, `the ${run.k} wins as a table`),
  h('table', null,
    h('thead', null, h('tr', null,
      h('th', { scope: 'col', class: 'l' }, 'win'),
      h('th', { scope: 'col' }, 'attempt number'),
      h('th', { scope: 'col' }, 'since last ÷ expected'))),
    h('tbody', null, run.wins.map((attempt, i) => h('tr', null,
      h('td', { class: 'l' }, String(i + 1)),
      h('td', null, count(attempt)),
      h('td', null, ((attempt - (run.wins[i - 1] ?? -1)) / run.perWin).toFixed(2))))),
    h('tfoot', null, h('tr', null,
      h('td', { class: 'l' }, `expected for ${run.k}`),
      h('td', null, count(run.expected)),
      h('td', null, run.k.toFixed(2))))),
  h('p', null, 'The client counts attempts up from 0. The server doesn’t check that.'));

// ---- the boards

const FIELDS = 12, ROWS = 20, MORE = 60;

/** One board: a small field for each run, then the table. */
function list(track) {
  const runs = boards[track], name = `${track} runs`, at = section(TRACKS[track]);
  fields[track] = [];
  if (!runs) {
    at.replaceChildren(heading(name, 'didn’t load'), retry(TRACKS[track], () => load([track])));
    return;
  }
  if (!runs.length) {
    at.replaceChildren(heading(name, 'none ranked'));
    return;
  }
  const ours = runs.filter(r => r.ours).length;

  const gallery = h('ul', { class: 'fields' }), body = h('tbody'), found = h('span', { role: 'status' });
  let term = '', cells = FIELDS, rows = ROWS;
  const moreCells = button('', () => { const from = cells; cells += MORE; fill(); focusOn(gallery, from); });
  const moreRows = button('', () => { const from = rows; rows += MORE; fill(); focusOn(body, from); });
  const focusOn = (parent, i) => parent.children[i]?.querySelector('a').focus();
  const fill = () => {
    const match = runs.filter(r => r.machine.raw.toLowerCase().includes(term));
    fields[track] = match.slice(0, cells).map(run => ({ run, canvas: h('canvas', { 'aria-hidden': 'true' }) }));
    gallery.replaceChildren(...fields[track].map(cell));
    body.replaceChildren(...match.slice(0, rows).map(run => row(run, runs[0].rate)));
    for (const [more, shown] of [[moreCells, cells], [moreRows, rows]]) {
      more.parentElement.hidden = match.length <= shown;
      more.textContent = `${count(Math.max(0, match.length - shown))} more`;
    }
    found.textContent = term && `${count(match.length)} of ${count(runs.length)}`;
    drawSmall(track);
  };
  at.replaceChildren(...[
    heading(name, `${runs.length} ranked, ${ours === runs.length ? 'all' : ours} sent by nockmark`,
      'height = attempts ÷ expected, dashed line = 1'),
    runs.length > ROWS && h('div', { class: 'bar' },
      h('input', {
        type: 'search', placeholder: 'hardware', 'aria-label': `Filter ${track} runs by hardware`,
        oninput: event => {
          term = event.target.value.trim().toLowerCase();
          [cells, rows] = [FIELDS, ROWS];
          fill();
        },
      }), found),
    gallery, h('div', { class: 'bar' }, moreCells),
    h('table', { class: 'board' }, head(track, runs), body), h('div', { class: 'bar' }, moreRows),
  ].filter(Boolean));
  fill();
}

const cell = ({ run, canvas }) => h('li', null, h('a', {
  href: address(run), 'aria-current': run === current?.run && 'true',
}, canvas,
  h('b', null, `${run.rank} `, typed(run.machine.name)),
  h('span', null, `${rate(run.rate)} verified`),
  h('span', { class: 'dim' }, `${rate(run.tried)} attempts ÷ time`)));

const thead = columns => h('thead', null, h('tr', null, columns.map((lines, i) =>
  h('th', { scope: 'col', class: !i && 'l' }, Array.isArray(lines) ? [lines[0], h('br'), lines[1]] : lines))));
/** A cell. On a phone each row is a list, and the label comes from its cell. */
const td = (label, text, name) => h('td', { class: name, 'data-label': label }, h('span', null, text));

const head = (track, runs) => thead([
  ['hardware,', 'reported'], [`verified ${spread(runs)}`, runs[0].unit],
  h('span', { class: 'unseen' }, 'verified, as a bar'), ['attempts ÷', 'time'],
  ['server', 'time, s'], ['est.', 'nock/day'], ['est.', '$/day'], ['est.', 'one block every'],
]);

function row(run, most) {
  const bar = h('i');
  bar.style.setProperty('width', `${run.rate / most * 100}%`);
  return h('tr', null,
    h('td', { class: 'l' }, `${run.rank} `, h('a', { href: address(run) }, typed(run.machine.name)),
      h('small', null, run.statement ?? typed(run.machine.detail))),
    td(`verified ${run.unit}`, rate(run.rate), 'rate'),
    h('td', { class: 'share' }, bar),
    td('attempts ÷ time', rate(run.tried)),
    td('server time, s', clock(run.seconds)),
    td('est. nock/day', nock(run.nock)),
    td('est. $/day', usd(run.usd)),
    td('est. one block every', wait(run.days)));
}

/** A board's small fields share one scale, set by the tallest it shows. */
function drawSmall(track) {
  const tallest = Math.max(1, ...fields[track].map(({ run }) => run.luck ?? 0));
  for (const { run, canvas } of fields[track]) small(run, canvas, tallest);
}

// ---- one second of each machine

const SECONDS = 8; // machines shown on each side, and as many again under one dot
let fills = []; // what draws each of them
let stop = () => {};
let seen = false; // whether it has filled by itself yet

/** Why a section about both boards has nothing, or not all, to show. */
const failed = () => Object.keys(TRACKS).filter(track => !boards[track])
  .map(track => `${track} runs didn’t load`).join(', ');

/** The spread of luck over every pooled rate. */
const luck = () => spread(pooled.flatMap(m => [m.zk, m.ai]).filter(Boolean));

function oneSecond() {
  if (!pooled.length) {
    section('second').replaceChildren(heading('one second', failed() || 'none ranked'));
    return;
  }
  section('second').replaceChildren(
    h('div', { class: 'title' },
      heading('one second', failed(), `verified ${luck()}`, h('span', { class: 'dot' })),
      h('button', { type: 'button', class: 'replay', onclick: replay }, 'replay 1 s')),
    h('div', { class: 'seconds' }));
  drawSeconds();
  if (!seen) watch.observe(section('second'));
}

function drawSeconds() {
  // Not there while the boards load, or load again.
  const caption = document.querySelector('#second .dot'), at = document.querySelector('.seconds');
  if (!caption) return;
  stop();
  const { hashes, macs, zk, ai } = second(pooled, economy, narrow.matches ? 2000 : 10000);
  caption.textContent = macs
    ? `1 dot = ${words(hashes)} hashes or ${rate(macs)} MAC, the same share of a block`
    : `1 dot = ${words(hashes)} hashes`;
  const drawn = [], fast = pools => pools.filter(pool => pool.dots);
  const speed = pool => `${rate(pool.rate)} ${pool.unit}`;
  const group = (track, pools) => pools.length > 0 && [
    h('h3', null, pools.length > SECONDS ? `${track}, the fastest ${SECONDS} of ${pools.length}` : track),
    h('ul', null, pools.slice(0, SECONDS).map(pool => {
      const canvas = h('canvas', { 'aria-hidden': 'true' });
      drawn.push([canvas, pool.dots]);
      return h('li', null,
        h('div', null, typed(pool.name), h('small', null, speed(pool)),
          pool.statement && h('small', null, pool.statement)),
        h('div', null, canvas));
    })),
  ];
  const slow = [...zk, ...ai].filter(pool => pool.dots === 0), rest = slow.length - SECONDS;
  at.replaceChildren(...[
    group('zk', fast(zk)), group('ai', fast(ai)),
    slow.length > 0 && h('div', { class: 'slow' }, h('h3', null, 'under 1 dot'), h('ul', null,
      slow.slice(0, SECONDS).map(pool => h('li', null, typed(pool.name),
        h('small', null, [speed(pool), pool.statement].filter(Boolean).join(' ')))),
      rest > 0 && h('li', null, `${rest} more`))),
    ai.length > 0 && !macs && h('p', { class: 'dim' }, 'No ai dots: today’s difficulty didn’t load.'),
  ].flat().filter(Boolean));
  fills = drawn.map(([canvas, dots]) => plain(canvas, dots));
}

/** Every machine's second again, in one second. */
function replay() {
  stop();
  stop = over(1000, share => { for (const fill of fills) fill(share); });
}
// Once by itself, when the section is first scrolled to.
const watch = new IntersectionObserver(entries => {
  if (!entries.some(entry => entry.isIntersecting)) return;
  watch.disconnect();
  seen = true;
  replay();
}, { rootMargin: '0px 0px -35%' });

// ---- hardware, and what it earns

let cents = TARIFF; // what the reader pays for a kWh

function hardware() {
  const all = pooled;
  if (!all.length) {
    section('hardware').replaceChildren(heading('hardware', failed() || 'none ranked'));
    return;
  }
  const costs = []; // each row's machine, and the two figures its electricity sets
  const price = () => {
    for (const { machine, cost, after } of costs) {
      const spent = electricity(machine.watts, cents), earned = machine.zk?.usd ?? null;
      cost.data = balance(spent);
      after.data = balance(spent == null || earned == null ? null : earned - spent);
    }
  };
  const none = why => [h('span', { 'aria-hidden': 'true' }, '–'), h('span', { class: 'unseen' }, why)];
  const line = machine => {
    const { name, zk, ai, watts } = machine;
    const cost = document.createTextNode(''), after = document.createTextNode('');
    costs.push({ machine, cost, after });
    const of = (pool, track, show) => pool ? show(pool) : none(boards[track] ? 'not tested' : 'didn’t load');
    return h('tr', null,
      h('td', { class: 'l' }, typed(name)),
      td('verified zk hashes/s', of(zk, 'zk', pool => rate(pool.rate)), 'rate'),
      td('verified ai MAC/s', of(ai, 'ai', pool => rate(pool.rate)), 'rate'),
      td('est. zk nock/day', of(zk, 'zk', pool => nock(pool.nock))),
      td('est. ai nock/day', of(ai, 'ai', pool => nock(pool.nock))),
      td('est. zk $/day', of(zk, 'zk', pool => usd(pool.usd))),
      td('watts mining zk', watts == null ? none('not measured') : count(watts)),
      td('electricity $/day', cost),
      td('est. zk $/day after it', after));
  };
  const body = h('tbody', null, all.slice(0, ROWS).map(line));
  const more = button(`${count(all.length - ROWS)} more`, () => {
    more.parentElement.remove();
    body.append(...all.slice(ROWS).map(line));
    price();
    const first = body.children[ROWS].firstChild;
    first.tabIndex = -1;
    first.focus();
  });
  section('hardware').replaceChildren(...[
    heading('hardware', failed(), 'runs pooled by name', `verified ${luck()}`, 'ai: its fastest kernel'),
    h('table', { class: 'board earnings' }, thead([
      ['hardware,', 'reported'], ['verified zk', 'hashes/s'], ['verified ai', 'MAC/s'],
      ['est. zk', 'nock/day'], ['est. ai', 'nock/day'], ['est. zk', '$/day'], ['watts,', 'mining zk'],
      ['electricity', '$/day'], ['est. zk $/day', 'after it'],
    ]), body),
    all.length > ROWS && h('div', { class: 'bar' }, more),
    h('p', { class: 'bar' }, h('label', null, 'electricity at ', h('input', {
      type: 'number', min: 0, step: .01, inputmode: 'decimal', value: Number.isNaN(cents) ? '' : cents,
      oninput: event => { cents = event.target.valueAsNumber; price(); },
    }), ' ¢/kWh')),
    h('p', { class: 'note' }, 'Watts are the card alone, from our own runs. ' +
      `${TARIFF} is the U.S. home average for August 2026. ` +
      'On a GPU, the dense-peak ai kernel needs compute capability 12.0, as on an RTX 5090.'),
  ].filter(Boolean));
  price();
}

// ---- difficulty

let days; // each puzzle's by day, null for one that didn't load
const CHARTS = { // the unit each is drawn in, and how its medians and one dot are written
  zk: { unit: 'hashes', show: rate, round: words },
  ai: { unit: 'MAC', show: power, round: v => power(v).replace('.00', '') },
};
for (const chart of Object.values(CHARTS)) {
  chart.canvas = h('canvas', { role: 'img' });
  chart.dot = h('span');
}
const readDays = track => days[track].filter(d => d.readings);

function difficulty() {
  const figure = (label, value) => h('div', null, h('dt', null, label), h('dd', null, value));
  const e = economy ?? {}, drawn = Object.keys(CHARTS).filter(track => days[track]?.length);
  const notes = track => drawn.includes(track) ? [
    `${track} ${CHARTS[track].unit} per block, daily median`, CHARTS[track].dot,
    readDays(track).length < days[track].length && 'gaps: no reading',
  ] : [days[track] ? `no ${track} readings` : `${track} didn’t load`];
  const chart = track => drawn.includes(track)
    ? [h('div', { class: 'days' }, CHARTS[track].canvas, months(days[track])), table(track)] : [];
  section('difficulty').replaceChildren(...[
    heading('difficulty', ...notes('zk')),
    economy !== undefined && h('dl', { class: 'now' },
      figure('zk difficulty', `${rate(e.zk)} hashes/block`),
      figure('ai difficulty', `${power(e.ai)} MAC/block`),
      figure('miner’s reward a block', `${e.reward == null ? '–' : e.reward.toLocaleString('en-GB')} NOCK`),
      figure('NOCK', e.price == null ? '–' : `$${e.price.toPrecision(3)}`),
      figure('read', e.age == null ? '–' : `${wait(e.age / 86400)} ago`)),
    ...chart('zk'),
    // Too few to draw is no news: today's figure is above.
    days.ai?.length !== 0 && h('h3', null, notes('ai').map(note => note && h('span', null, note))),
    ...chart('ai'),
    Object.values(days).includes(null) && retry('difficulty', loadDays),
  ].filter(Boolean));
  for (const track of drawn) {
    const { canvas, unit, show } = CHARTS[track], read = readDays(track);
    canvas.setAttribute('aria-label', `${track} difficulty by day, ${show(read[0].median)} ${unit} a ` +
      `block on ${day(read[0].start)} and ${show(read.at(-1).median)} on ${day(read.at(-1).start)}. ` +
      'Every day is in the table below.');
  }
  drawDays();
}

/** The name of each month under its first day, where there is room for it. */
const months = days => days.map(({ start }, i) => {
  if (new Date(start).getUTCDate() !== 1 || i > days.length * .92) return null;
  const label = h('span', null, month(start));
  label.style.setProperty('left', `${i / days.length * 100}%`);
  return label;
});

const table = track => h('details', null,
  h('summary', null, `the ${readDays(track).length} ${track} days as a table`),
  h('table', null, thead(['day', 'median', 'readings']), h('tbody', null, readDays(track).map(d => h('tr', null,
    h('td', { class: 'l' }, day(d.start)), h('td', null, CHARTS[track].show(d.median)),
    h('td', null, count(d.readings)))))));

function drawDays() {
  for (const [track, { canvas, dot, unit, round }] of Object.entries(CHARTS)) {
    if (!canvas.isConnected) continue;
    dot.textContent = `1 dot = ${round(columns(canvas, days[track].map(d => d.median)))} ${unit}`;
  }
}

async function loadDays() {
  section('difficulty').querySelector('h2').replaceWith(heading('difficulty', 'loading'));
  const read = async track => {
    try {
      // The longest the server gives.
      return JSON.parse(await get(`/economics/history?track=${track}&hours=2160`, 30)).points;
    } catch (error) {
      console.error(error);
      return null;
    }
  };
  days = difficulties(...await Promise.all(['zk', 'ai'].map(read)));
  difficulty();
}

// ---- how to send a run: one of the ways in index.html at a time

const ways = [...document.querySelectorAll('.way')];
const picks = ways.map((way, i) => {
  const name = way.querySelector('h3'), commands = way.querySelector('pre');
  // Too long a line scrolls, so the keyboard has to reach it.
  for (const [key, value] of [['tabindex', 0], ['role', 'region'], ['aria-label', `${name.textContent}, commands`]]) {
    commands.setAttribute(key, value);
  }
  name.remove();
  return button(name.textContent, () => pick(i));
});
const pick = chosen => ways.forEach((way, i) => {
  way.hidden = i !== chosen;
  picks[i].setAttribute('aria-pressed', i === chosen);
});
ways[0].before(h('div', { class: 'bar', role: 'group', 'aria-label': 'Hardware and puzzle' }, picks));
pick(0);

// ---- loading, and moving between runs

async function get(path, seconds) {
  const res = await fetch(path, { signal: AbortSignal.timeout(seconds * 1000) });
  if (!res.ok) throw new Error(`${path}: ${res.status}`);
  return res.text();
}

async function load(tracks) {
  for (const [id, name] of [...tracks.map(track => [TRACKS[track], `${track} runs`]),
    ['second', 'one second'], ['hardware', 'hardware']]) {
    section(id).querySelector('h2').replaceWith(heading(name, 'loading'));
  }
  // This server may have no economics: then what comes of them is a dash.
  const today = get('/economics', 10).then(economics).catch(() => null);
  await Promise.all(tracks.map(async track => {
    try {
      const text = await get(`/leaderboard?track=${track}`, 30);
      boards[track] = board(track, text, (await today)?.reward);
      older[track] = unranked(text);
    } catch (error) {
      console.error(error);
      boards[track] = null;
    }
  }));
  economy = await today;
  pooled = machines(boards.zk ?? [], boards.ai ?? []);
  for (const track of tracks) list(track);
  oneSecond();
  hardware();
  if (days !== undefined) difficulty();
  const unlisted = (older.zk ?? 0) + (older.ai ?? 0);
  section('unranked').textContent = unlisted ? `${count(unlisted)} older, unranked runs are in the JSON. ` : '';
  const before = current?.run;
  show(asked());
  if (current?.run !== before) current?.field.play();
}

// A run's link, or the site's name, moves to it without loading the page again.
// Back and Forward only change the run: the browser puts the page back where it was.
addEventListener('click', event => {
  const a = event.target.closest?.('a[href^="/zk/"], a[href^="/ai/"], h1 a');
  if (!a || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
  event.preventDefault();
  if (a.href !== location.href) history.pushState(null, '', a.href);
  show(asked(), { play: true, focus: true });
  scrollTo(0, 0);
});
addEventListener('popstate', () => {
  const before = current?.run;
  show(asked());
  if (current && current.run !== before) top.querySelector('h2').focus({ preventScroll: true });
});

function redraw() {
  current?.field.lay();
  for (const track in fields) drawSmall(track);
  drawSeconds();
  drawDays();
}
// Only when the drawings no longer fit: a phone also calls it a resize when its
// address bar slides away, and that would cut the opening fill short.
const room = () => `${innerWidth} ${devicePixelRatio}`;
let drawnFor = room(), waiting;
addEventListener('resize', () => {
  if (room() === drawnFor) return;
  drawnFor = room();
  cancelAnimationFrame(waiting);
  waiting = requestAnimationFrame(redraw);
});
matchMedia('(prefers-color-scheme: dark)').addEventListener('change', redraw);

top.append(h('p', { class: 'loading' }, 'loading'));
let touched = false;
for (const sign of ['wheel', 'touchstart', 'pointerdown', 'keydown']) {
  addEventListener(sign, () => { touched = true; }, { once: true, passive: true });
}
Promise.all([load(Object.keys(TRACKS)), loadDays()]).then(() => {
  // An address like #hardware was followed before there was a page above it.
  if (!touched && location.hash.length > 1) {
    section(location.hash.slice(1))?.scrollIntoView();
  }
});
