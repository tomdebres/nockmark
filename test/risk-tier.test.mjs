// This repo's own Risk tier setup, from devkit's templates/risk-tier.test.mjs
// (kit-install --risk-tier): change it there, not here. Its high-risk table
// (REVIEW.md, or .github/high-risk-paths.md in a public repo), the CODEOWNERS
// made from it, the two workflows, and that the kit's scripts are the ones
// devkit tested. How those scripts behave is tested in devkit, not here.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { codeowners, parseRules, readTable } from '../scripts/risk-tier.mjs';

const ROOT = path.resolve(import.meta.dirname, '..');
// The sha256 of each script as devkit tested it. A change to one in devkit's
// templates/ changes its line here, and kit-install --update brings both.
const TESTED = {
  'scripts/risk-tier.mjs': '1b2d2137a8b0b71ca7245be7b097f14bcd9865e12faefcb235aaf990d6154686',
  'scripts/review-round.mjs': 'ca3b5450f68e143874f7f39df5b367387d73f103c624f1ae04d5343381114866',
};

const table = readTable(ROOT);
const ours = parseRules(table.text);

test('the high-risk table is there, every row with a reason', () => {
  for (const r of ours) assert.ok(r.why.length > 20, `${r.glob}: "${r.why}"`);
});

test('every row names files that exist: a rename can\'t quietly drop a path off the list', () => {
  const files = execFileSync('git', ['ls-files', '--cached', '--others', '--exclude-standard'], { cwd: ROOT, encoding: 'utf8' })
    .split('\n').filter(Boolean);
  for (const r of ours) {
    assert.ok(files.some((f) => r.re.test(f)), `${r.glob} matches no file in the repo`);
  }
});

test('the gate guards itself: its table, script, workflows and CODEOWNERS are high-risk', () => {
  for (const p of [table.file, 'scripts/risk-tier.mjs', '.github/workflows/risk-tier.yml',
    '.github/workflows/risk-tier-review.yml', '.github/CODEOWNERS']) {
    assert.ok(ours.some((r) => r.counts === 'any' && r.re.test(p)), `${p} isn't on the list`);
  }
});

test('.github/CODEOWNERS is what the table generates', () => {
  assert.equal(readFileSync(path.join(ROOT, '.github/CODEOWNERS'), 'utf8'), codeowners(ours),
    'regenerate: node scripts/risk-tier.mjs codeowners > .github/CODEOWNERS');
});

test('the workflow runs main\'s code for any base, and reruns when the base changes', () => {
  const yml = readFileSync(path.join(ROOT, '.github/workflows/risk-tier.yml'), 'utf8');
  assert.match(yml, /^ {2}pull_request_target:$/m);
  assert.match(yml, /^ {4}name: Risk tier$/m);
  assert.match(yml, /^ {10}ref: \$\{\{ github\.event\.repository\.default_branch \}\}$/m);
  assert.doesNotMatch(yml, /base\.ref|head\.ref|head\.sha|refs\/pull/);
  const types = yml.slice(yml.indexOf('pull_request_target:'), yml.indexOf('concurrency:'));
  for (const t of ['opened', 'synchronize', 'reopened', 'edited', 'ready_for_review']) assert.match(types, new RegExp(`- ${t}$`, 'm'));
  // Labels decide nothing, so they start no run.
  assert.doesNotMatch(types, /labeled/);
});

test('a review reports no Risk tier of its own; its workflow reruns main\'s instead', () => {
  const dir = path.join(ROOT, '.github/workflows');
  const tier = readFileSync(path.join(dir, 'risk-tier.yml'), 'utf8');
  assert.doesNotMatch(tier, /^ {2}pull_request_review:/m);
  const yml = readFileSync(path.join(dir, 'risk-tier-review.yml'), 'utf8');
  assert.match(yml, /^ {2}pull_request_review:\n {4}types:\n {6}- submitted\n {6}- dismissed\n/m);
  assert.match(yml, /^ {2}actions: write$/m);
  assert.match(yml, /^ {10}ref: \$\{\{ github\.event\.repository\.default_branch \}\}$/m);
  assert.match(yml, /node scripts\/risk-tier\.mjs rerun --repo "\$GITHUB_REPOSITORY" --pr "\$PR"$/m);
  assert.match(yml, /group: risk-tier-review-/);
  // No other job may answer for the required check.
  for (const f of readdirSync(dir).filter((f) => /\.ya?ml$/.test(f) && f !== 'risk-tier.yml')) {
    assert.doesNotMatch(readFileSync(path.join(dir, f), 'utf8'), /^\s*name: Risk tier\s*$/m, f);
  }
});

test('the kit\'s scripts are the ones devkit tested, byte for byte', () => {
  for (const [file, want] of Object.entries(TESTED)) {
    // Risk tier is there (imported above); the reviewer is its own choice.
    if (file === 'scripts/review-round.mjs' && !existsSync(path.join(ROOT, file))) continue;
    assert.equal(createHash('sha256').update(readFileSync(path.join(ROOT, file))).digest('hex'), want,
      `${file} isn't the copy devkit tested, and nothing here tests how it behaves: change it in devkit, then kit-install --update`);
  }
});
