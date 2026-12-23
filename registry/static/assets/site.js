// The new home page: one run as a field, and both boards.
import { board, clock, count, day, nock, opening, rate, spread, usd, wait } from '/assets/numbers.js';
import { Field, small } from '/assets/field.js';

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

const TRACKS = { zk: 'runs', ai: 'ai' }; // each board, and its section in next.html
const boards = {}; // each board's runs, or null when they didn't load
const fields = {}; // the small fields each board shows
let current; // the run at the top of the page, and its field
const top = document.getElementById('run');

// ---- the run at the top

const hash = r => `#run-${r.track}-${r.id}`;

/** The run the address asks for, the opening one when it asks for none, and
 *  undefined when it is about something else, like #ai. `missing` says what
 *  became of a run that isn't here. */
function asked() {
  const first = opening(boards.zk ?? [], boards.ai ?? []);
  const [, track, id] = location.hash.match(/^#run-(zk|ai)-(\d+)$/) ?? [];
  if (!track) return { run: location.hash.length > 1 && current ? undefined : first };
  const run = boards[track]?.find(r => r.id === Number(id));
  return run ? { run } : {
    run: first,
    missing: boards[track] ? `${track} run ${id} isn’t ranked` : `${track} run ${id} didn’t load`,
  };
}

function show({ run, missing }, { play = false, focus = false } = {}) {
  if (run === undefined) return;
  top.hidden = !run;
  if (!run) { current = null; return; }
  if (run !== current?.run || missing || top.querySelector('.missing')) draw(run, missing);
  if (play) current.field.play();
  if (focus) top.querySelector('h2').focus({ preventScroll: true });
  for (const a of document.querySelectorAll('.fields a')) {
    if (a.hash === hash(run)) a.setAttribute('aria-current', 'true');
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
  const runs = boards[track], section = document.getElementById(TRACKS[track]);
  const heading = h('h2', { tabindex: -1 }, `${track} runs`);
  fields[track] = [];
  if (!runs) {
    heading.append(h('span', null, 'didn’t load'));
    section.replaceChildren(heading, h('p', null, button('try again', async () => {
      await load([track]);
      section.querySelector('h2').focus({ preventScroll: true });
    })));
    return;
  }
  if (!runs.length) {
    heading.append(h('span', null, 'none ranked'));
    section.replaceChildren(heading);
    return;
  }
  const ours = runs.filter(r => r.ours).length;
  heading.append(
    h('span', null, `${runs.length} ranked, ${ours === runs.length ? 'all' : ours} sent by nockmark`),
    h('span', null, 'height = attempts ÷ expected, dashed line = 1'));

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
  section.replaceChildren(...[
    heading,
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
  href: hash(run), 'aria-current': run === current?.run && 'true',
}, canvas,
  h('b', null, `${run.rank} `, typed(run.machine.name)),
  h('span', null, `${rate(run.rate)} verified`),
  h('span', { class: 'dim' }, `${rate(run.tried)} attempts ÷ time`)));

const head = (track, runs) => h('thead', null, h('tr', null, [
  ['hardware,', 'reported'], [`verified ${spread(runs)}`, runs[0].unit], null, ['attempts ÷', 'time'],
  ['server', 'time, s'], ['est.', 'nock/day'], ['est.', '$/day'], ['est.', 'one block every'],
].map((lines, i) => h('th', { scope: 'col', class: !i && 'l' }, lines
  ? [lines[0], h('br'), lines[1]]
  : h('span', { class: 'unseen' }, 'verified, as a bar')))));

function row(run, most) {
  // On a phone each row is a list, and the label comes from its cell.
  const td = (label, text, name) => h('td', { class: name, 'data-label': label }, h('span', null, text));
  const bar = h('i');
  bar.style.setProperty('width', `${run.rate / most * 100}%`);
  return h('tr', null,
    h('td', { class: 'l' }, `${run.rank} `, h('a', { href: hash(run) }, typed(run.machine.name)),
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

// ---- loading, and moving between runs

async function get(path, seconds) {
  const res = await fetch(path, { signal: AbortSignal.timeout(seconds * 1000) });
  if (!res.ok) throw new Error(`${path}: ${res.status}`);
  return res.text();
}

async function load(tracks) {
  for (const track of tracks) {
    document.querySelector(`#${TRACKS[track]} h2`).replaceChildren(`${track} runs`, h('span', null, 'loading'));
  }
  // Without the reward (this server may have no economics) a wait is a dash.
  const reward = get('/economics', 10).then(text => JSON.parse(text).block_reward_nock ?? null)
    .catch(() => null);
  await Promise.all(tracks.map(async track => {
    try {
      const text = await get(`/leaderboard?track=${track}`, 30);
      boards[track] = board(track, text, await reward);
    } catch (error) {
      console.error(error);
      boards[track] = null;
    }
  }));
  for (const track of tracks) list(track);
  const before = current?.run;
  show(asked());
  if (current?.run !== before) current?.field.play();
}

// A run's link moves to it. Back, Forward and a typed address only change the
// run: the browser puts the page back where it was.
addEventListener('click', event => {
  const a = event.target.closest?.('a[href^="#run-"]');
  if (!a || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
  event.preventDefault();
  if (a.hash !== location.hash) history.pushState(null, '', a.hash);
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
load(Object.keys(TRACKS));
