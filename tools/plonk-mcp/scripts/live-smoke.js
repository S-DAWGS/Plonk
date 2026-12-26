#!/usr/bin/env node
// Opt-in live smoke test against a RUNNING Plonk app.
//
//   PLONK_LIVE_SMOKE=1 PLONK_SOCKET=/abs/path/to/plonk.sock npm run smoke:live
//
// Use a disposable blank document and do not touch Plonk while it runs:
// plonk_undo undoes whatever edit came last, including yours.
// Steps: inspect → add_box → inspect → undo → inspect. It stops at the first
// surprise and never repeats a mutation.

import { fileURLToPath } from 'node:url';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StdioClientTransport, getDefaultEnvironment } from '@modelcontextprotocol/sdk/client/stdio.js';

const SERVER = fileURLToPath(new URL('../src/index.js', import.meta.url));

/** Run the smoke sequence. Throws on the first failure. */
export async function runSmoke({ socketPath, timeoutMs, log = (m) => console.error(m) }) {
  const env = { ...getDefaultEnvironment(), PLONK_SOCKET: socketPath };
  if (timeoutMs) env.PLONK_TIMEOUT_MS = String(timeoutMs);
  const client = new Client({ name: 'plonk-mcp-live-smoke', version: '0.0.0' });
  await client.connect(new StdioClientTransport({ command: process.execPath, args: [SERVER], env, stderr: 'inherit' }));

  const call = async (name, args = {}) => {
    const res = await client.callTool({ name, arguments: args });
    const text = res.content.map((c) => c.text).join('\n');
    if (res.isError) throw new Error(`${name} failed: ${text}`);
    log(`  ${name} → ${text}`);
    return res.structuredContent ?? {};
  };
  const bodyCount = async () => {
    const { body_count: n } = await call('plonk_inspect');
    if (!Number.isInteger(n)) throw new Error('inspect result has no integer body_count');
    return n;
  };

  try {
    log('1. inspect');
    const start = await bodyCount();
    if (start !== 0) {
      throw new Error(`the document has ${start} bodies; open a disposable BLANK document first. Nothing was changed.`);
    }
    log('2. add_box');
    await call('plonk_add_box', { origin: [0, 0, 0], size: [10, 20, 30] });
    log('3. inspect');
    const added = await bodyCount();
    if (added !== 1) throw new Error(`expected 1 body after add_box, found ${added}. Not undoing; check Plonk by hand.`);
    log('4. undo');
    await call('plonk_undo');
    log('5. inspect');
    const end = await bodyCount();
    if (end !== 0) throw new Error(`expected 0 bodies after undo, found ${end}. Check Plonk by hand.`);
    log('Live smoke passed.');
  } finally {
    await client.close();
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (process.env.PLONK_LIVE_SMOKE !== '1') {
    console.error('Refusing to run: this edits the open Plonk document. Set PLONK_LIVE_SMOKE=1 to opt in.');
    process.exit(2);
  }
  if (!process.env.PLONK_SOCKET) {
    console.error('Set PLONK_SOCKET to the absolute path of the running Plonk socket.');
    process.exit(2);
  }
  try {
    await runSmoke({ socketPath: process.env.PLONK_SOCKET });
  } catch (err) {
    console.error(`Live smoke FAILED: ${err.message}`);
    process.exit(1);
  }
}
