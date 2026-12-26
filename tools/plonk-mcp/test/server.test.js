// End-to-end: a real MCP SDK client spawns the real server over stdio, and
// the server talks to a fake Plonk on a Unix socket.

import { after, before, beforeEach, describe, test } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { chmod, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StdioClientTransport, getDefaultEnvironment } from '@modelcontextprotocol/sdk/client/stdio.js';
import { defaultSocketPath } from '../src/client.js';
import { makePrivateDir, startFakePlonk, statefulPlonk } from './fake-plonk.js';

const SERVER = fileURLToPath(new URL('../src/index.js', import.meta.url));
const TIMEOUT_MS = 400;

async function connectClient(env) {
  const transport = new StdioClientTransport({
    command: process.execPath,
    args: [SERVER],
    env: { ...getDefaultEnvironment(), ...env },
    stderr: 'pipe',
  });
  const client = new Client({ name: 'plonk-mcp-test', version: '0.0.0' });
  await client.connect(transport);
  return client;
}

const text = (res) => res.content.map((c) => c.text).join('\n');
const UUIDISH = /^[0-9a-f-]{36}$/;

describe('plonk-mcp over stdio with a fake Plonk', () => {
  let fake;
  let client;

  before(async () => {
    fake = await startFakePlonk();
    client = await connectClient({ PLONK_SOCKET: fake.socketPath, PLONK_TIMEOUT_MS: String(TIMEOUT_MS) });
  });
  after(async () => {
    await client?.close();
    await fake?.close();
  });
  beforeEach(() => {
    fake.reset();
    fake.respond = (req) => ({ id: req.id, ok: true, result: { body_count: 1 } });
  });

  test('lists exactly the three tools with the right hints', async () => {
    const { tools } = await client.listTools();
    const byName = Object.fromEntries(tools.map((t) => [t.name, t]));
    assert.deepEqual(Object.keys(byName).sort(), ['plonk_add_box', 'plonk_inspect', 'plonk_undo']);

    assert.equal(byName.plonk_inspect.annotations.readOnlyHint, true);
    assert.equal(byName.plonk_inspect.annotations.openWorldHint, false);

    assert.equal(byName.plonk_add_box.annotations.readOnlyHint, false);
    assert.equal(byName.plonk_add_box.annotations.idempotentHint, false);
    assert.deepEqual(byName.plonk_add_box.inputSchema.required.sort(), ['origin', 'size']);

    assert.equal(byName.plonk_undo.annotations.readOnlyHint, false);
    assert.equal(byName.plonk_undo.annotations.destructiveHint, true);
    assert.equal(byName.plonk_undo.annotations.idempotentHint, false);
    assert.match(byName.plonk_undo.description, /most recent edit/);
    assert.match(byName.plonk_undo.description, /by hand/);
  });

  test('inspect sends one exact JSON line and returns the result', async () => {
    fake.respond = (req) => ({ id: req.id, ok: true, result: { body_count: 1 } });
    const res = await client.callTool({ name: 'plonk_inspect', arguments: {} });
    assert.ok(!res.isError, text(res));
    assert.deepEqual(res.structuredContent, { body_count: 1 });
    assert.deepEqual(JSON.parse(text(res)), { body_count: 1 });

    assert.equal(fake.connections, 1);
    assert.equal(fake.lines.length, 1);
    const { id } = fake.requests[0];
    assert.match(id, UUIDISH);
    assert.equal(fake.lines[0], `{"id":"${id}","op":"inspect"}\n`);
  });

  test('add_box sends origin and size in mm', async () => {
    const res = await client.callTool({ name: 'plonk_add_box', arguments: { origin: [0, 0, 0], size: [10, 20, 30] } });
    assert.ok(!res.isError, text(res));
    const { id } = fake.requests[0];
    assert.equal(fake.lines[0], `{"id":"${id}","op":"add_box","origin":[0,0,0],"size":[10,20,30]}\n`);
  });

  test('undo sends the undo op', async () => {
    const res = await client.callTool({ name: 'plonk_undo', arguments: {} });
    assert.ok(!res.isError, text(res));
    const { id } = fake.requests[0];
    assert.equal(fake.lines[0], `{"id":"${id}","op":"undo"}\n`);
  });

  test('every call uses a new connection and a new id', async () => {
    for (let i = 0; i < 5; i++) await client.callTool({ name: 'plonk_inspect', arguments: {} });
    assert.equal(fake.connections, 5);
    assert.equal(new Set(fake.requests.map((r) => r.id)).size, 5);
  });

  test('bad add_box arguments are rejected and nothing is sent', async () => {
    const bad = [
      { origin: [0, 0], size: [1, 1, 1] },
      { origin: [0, 0, 0], size: [1, 0, 1] },
      { origin: [0, 0, 0], size: [1, -5, 1] },
      { origin: [0, '1', 0], size: [1, 1, 1] },
      { origin: [0, 0, 0] },
      { origin: [0, 0, 0], size: [1, 1e309, 1] }, // JSON turns 1e309 into Infinity -> null
    ];
    for (const args of bad) {
      let res;
      try {
        res = await client.callTool({ name: 'plonk_add_box', arguments: args });
      } catch (err) {
        // Some SDK versions surface validation as a JSON-RPC error instead.
        res = { isError: true, content: [{ type: 'text', text: err.message }] };
      }
      assert.equal(res.isError, true, JSON.stringify(args));
    }
    assert.equal(fake.connections, 0);
  });

  test('an app error (ok:false) is reported clearly', async () => {
    fake.respond = (req) => ({ id: req.id, ok: false, error: 'no document is open' });
    const res = await client.callTool({ name: 'plonk_add_box', arguments: { origin: [0, 0, 0], size: [1, 1, 1] } });
    assert.equal(res.isError, true);
    assert.equal(text(res), 'Plonk refused add_box: no document is open');
  });

  const lostReplies = {
    'wrong id': (req) => ({ id: `${req.id}-x`, ok: true, result: {} }),
    'not JSON': () => 'hello\n',
    'not UTF-8': () => Buffer.from([0x7b, 0xff, 0xfe, 0x7d, 0x0a]),
    'missing ok': (req) => ({ id: req.id, result: {} }),
    'closed without newline': (req, _raw, sock) => {
      sock.end(JSON.stringify({ id: req.id, ok: true, result: {} }));
      return null;
    },
    'longer than 64 KiB': () => 'x'.repeat(70 * 1024),
    'no reply (timeout)': () => null,
  };

  for (const [name, respond] of Object.entries(lostReplies)) {
    test(`mutation with a lost reply (${name}) says inspect first and is not retried`, async () => {
      fake.respond = respond;
      const res = await client.callTool({ name: 'plonk_add_box', arguments: { origin: [1, 2, 3], size: [4, 5, 6] } });
      assert.equal(res.isError, true);
      assert.match(text(res), /may or may not have applied it/);
      assert.match(text(res), /Do not repeat this call\. Call plonk_inspect first/);
      assert.equal(fake.connections, 1, 'must not retry');
      assert.equal(fake.lines.length, 1, 'must not retry');
    });
  }

  test('undo with a lost reply is not retried either', async () => {
    fake.respond = () => null;
    const res = await client.callTool({ name: 'plonk_undo', arguments: {} });
    assert.equal(res.isError, true);
    assert.match(text(res), /did not reply within 400 ms/);
    assert.match(text(res), /Call plonk_inspect first/);
    assert.equal(fake.connections, 1);
  });

  test('inspect with a lost reply says it is safe to call again', async () => {
    fake.respond = () => 'garbage\n';
    const res = await client.callTool({ name: 'plonk_inspect', arguments: {} });
    assert.equal(res.isError, true);
    assert.match(text(res), /malformed reply.*safe to call again/s);
    assert.equal(fake.connections, 1);
  });

  test('a reply of exactly 64 KiB including newline is accepted; one byte more is not', async () => {
    const fit = (req, total) => {
      const shell = JSON.stringify({ id: req.id, ok: true, result: { pad: '' } });
      return `${JSON.stringify({ id: req.id, ok: true, result: { pad: 'a'.repeat(total - 1 - shell.length) } })}\n`;
    };
    fake.respond = (req) => fit(req, 64 * 1024);
    let res = await client.callTool({ name: 'plonk_inspect', arguments: {} });
    assert.ok(!res.isError, text(res));
    assert.equal(res.structuredContent.pad.length > 60000, true);

    fake.respond = (req) => fit(req, 64 * 1024 + 1);
    res = await client.callTool({ name: 'plonk_inspect', arguments: {} });
    assert.equal(res.isError, true);
    assert.match(text(res), /longer than 65536 bytes/);
  });
});

describe('socket configuration errors', () => {
  const call = async (env, name = 'plonk_add_box') => {
    const client = await connectClient({ PLONK_TIMEOUT_MS: String(TIMEOUT_MS), ...env });
    try {
      return await client.callTool({
        name,
        arguments: name === 'plonk_add_box' ? { origin: [0, 0, 0], size: [1, 1, 1] } : {},
      });
    } finally {
      await client.close();
    }
  };

  // A home folder of its own, so these never reach a Plonk that is really open.
  // It sits in /tmp because the whole socket path must stay under 104 bytes.
  const withHome = async (run) => {
    const home = await mkdtemp('/tmp/pmcp-');
    try {
      await run(home, defaultSocketPath({ home, env: {} }));
    } finally {
      await rm(home, { recursive: true, force: true });
    }
  };

  test('PLONK_SOCKET not set, live control off', async () => {
    await withHome(async (home, expected) => {
      const res = await call({ PLONK_SOCKET: '', HOME: home, XDG_DATA_HOME: '' });
      assert.equal(res.isError, true);
      assert.ok(text(res).includes(expected), text(res));
      assert.match(text(res), /turn on Live control/);
      assert.match(text(res), /Nothing was sent/);
    });
  });

  test("PLONK_SOCKET not set, live control on: uses Plonk's own path", async () => {
    await withHome(async (home, expected) => {
      const dir = path.dirname(expected);
      await mkdir(dir, { recursive: true });
      await chmod(dir, 0o700);
      const fake = await startFakePlonk({ dir });
      try {
        assert.equal(fake.socketPath, expected);
        const res = await call({ PLONK_SOCKET: '', HOME: home, XDG_DATA_HOME: '' }, 'plonk_inspect');
        assert.notEqual(res.isError, true, text(res));
        assert.equal(fake.requests.length, 1);
      } finally {
        await fake.close();
      }
    });
  });

  test('the default path on macOS', () => {
    assert.equal(
      defaultSocketPath({ platform: 'darwin', home: '/Users/someone' }),
      '/Users/someone/Library/Application Support/Plonk/live/plonk.sock',
    );
  });

  test('relative PLONK_SOCKET', async () => {
    const res = await call({ PLONK_SOCKET: 'plonk.sock' });
    assert.match(text(res), /must be an absolute path/);
  });

  test('missing socket file', async () => {
    const dir = await makePrivateDir();
    try {
      const res = await call({ PLONK_SOCKET: path.join(dir, 'nope.sock') });
      assert.equal(res.isError, true);
      assert.match(text(res), /No Plonk socket at .*turn on Live control/);
      assert.match(text(res), /Nothing was sent/);
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  test('path that is not a socket', async () => {
    const dir = await makePrivateDir();
    try {
      const file = path.join(dir, 'plonk.sock');
      await writeFile(file, '');
      const res = await call({ PLONK_SOCKET: file }, 'plonk_inspect');
      assert.match(text(res), /is not a Unix socket/);
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  test('path that is too long for a Unix socket', async () => {
    const res = await call({ PLONK_SOCKET: `/${'a'.repeat(120)}/plonk.sock` }, 'plonk_inspect');
    assert.match(text(res), /longer than 103 bytes/);
  });

  test('socket in a directory others can write to is refused', async () => {
    const dir = await makePrivateDir();
    const shared = path.join(dir, 's');
    await mkdir(shared);
    const fake = await startFakePlonk({ dir: shared });
    try {
      await chmod(shared, 0o777);
      const res = await call({ PLONK_SOCKET: fake.socketPath });
      assert.equal(res.isError, true);
      assert.match(text(res), /can be written by other users/);
      assert.equal(fake.connections, 0);
    } finally {
      await fake.close();
      await rm(dir, { recursive: true, force: true });
    }
  });
});

describe('stdout stays MCP-only', () => {
  test('every stdout line is a JSON-RPC message, logs go to stderr', async () => {
    const dir = await makePrivateDir();
    const child = spawn(process.execPath, [SERVER], {
      env: { ...process.env, PLONK_SOCKET: path.join(dir, 'missing.sock'), PLONK_TIMEOUT_MS: 'bogus' },
      stdio: ['pipe', 'pipe', 'pipe'],
    });
    let out = '';
    let err = '';
    child.stdout.on('data', (d) => (out += d));
    child.stderr.on('data', (d) => (err += d));
    const send = (msg) => child.stdin.write(`${JSON.stringify(msg)}\n`);
    send({
      jsonrpc: '2.0',
      id: 1,
      method: 'initialize',
      params: { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'raw', version: '0' } },
    });
    send({ jsonrpc: '2.0', method: 'notifications/initialized' });
    send({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'plonk_inspect', arguments: {} } });

    const deadline = Date.now() + 5000;
    while (!out.includes('"id":2') && Date.now() < deadline) await new Promise((r) => setTimeout(r, 20));
    child.kill();
    await rm(dir, { recursive: true, force: true });

    const lines = out.split('\n').filter(Boolean);
    assert.ok(lines.length >= 2, out);
    for (const line of lines) assert.equal(JSON.parse(line).jsonrpc, '2.0');
    assert.match(err, /ready on stdio/);
    assert.match(err, /ignoring PLONK_TIMEOUT_MS/);
  });
});

describe('stateful round trip', () => {
  test('inspect → add_box → inspect → undo → inspect', async () => {
    const fake = await startFakePlonk();
    fake.respond = statefulPlonk();
    const client = await connectClient({ PLONK_SOCKET: fake.socketPath });
    try {
      const count = async () => (await client.callTool({ name: 'plonk_inspect', arguments: {} })).structuredContent.body_count;
      assert.equal(await count(), 0);
      await client.callTool({ name: 'plonk_add_box', arguments: { origin: [0, 0, 0], size: [10, 20, 30] } });
      assert.equal(await count(), 1);
      await client.callTool({ name: 'plonk_undo', arguments: {} });
      assert.equal(await count(), 0);
      const res = await client.callTool({ name: 'plonk_undo', arguments: {} });
      assert.equal(text(res), 'Plonk refused undo: nothing to undo');
    } finally {
      await client.close();
      await fake.close();
    }
  });
});
