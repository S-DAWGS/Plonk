// Checks the live smoke script's logic against the fake Plonk. This is NOT a
// live test: it never touches a real Plonk app.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { runSmoke } from '../scripts/live-smoke.js';
import { startFakePlonk, statefulPlonk } from './fake-plonk.js';

const SCRIPT = fileURLToPath(new URL('../scripts/live-smoke.js', import.meta.url));

test('smoke script passes against a blank fake document', async () => {
  const fake = await startFakePlonk();
  fake.respond = statefulPlonk();
  const log = [];
  try {
    await runSmoke({ socketPath: fake.socketPath, log: (m) => log.push(m) });
    assert.deepEqual(fake.requests.map((r) => r.op), ['inspect', 'add_box', 'inspect', 'undo', 'inspect']);
    assert.equal(log.at(-1), 'Live smoke passed.');
  } finally {
    await fake.close();
  }
});

test('smoke script refuses a non-blank document and changes nothing', async () => {
  const fake = await startFakePlonk();
  fake.respond = (req) => ({ id: req.id, ok: true, result: { body_count: 3 } });
  try {
    await assert.rejects(runSmoke({ socketPath: fake.socketPath, log: () => {} }), /BLANK document/);
    assert.deepEqual(fake.requests.map((r) => r.op), ['inspect']);
  } finally {
    await fake.close();
  }
});

test('smoke script does not undo if add_box did not add exactly one body', async () => {
  const fake = await startFakePlonk();
  let n = 0;
  fake.respond = (req) => {
    if (req.op === 'add_box') n += 2; // misbehaving app
    return { id: req.id, ok: true, result: { body_count: n } };
  };
  try {
    await assert.rejects(runSmoke({ socketPath: fake.socketPath, log: () => {} }), /Not undoing/);
    assert.deepEqual(fake.requests.map((r) => r.op), ['inspect', 'add_box', 'inspect']);
  } finally {
    await fake.close();
  }
});

test('smoke script will not run without PLONK_LIVE_SMOKE=1', () => {
  const env = { ...process.env, PLONK_SOCKET: '/nonexistent/plonk.sock' };
  delete env.PLONK_LIVE_SMOKE;
  const r = spawnSync(process.execPath, [SCRIPT], { env, encoding: 'utf8' });
  assert.equal(r.status, 2);
  assert.match(r.stderr, /PLONK_LIVE_SMOKE=1/);
});
