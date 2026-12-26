// A fake Plonk bridge on a Unix socket, for tests.
// Set `fake.respond = (request, rawLine, socket) => reply` where reply is:
//   an object  -> sent as one JSON line
//   a string or Buffer -> written as-is (lets tests send broken replies)
//   null       -> say nothing and keep the connection open (timeout tests)
// Every received line is recorded in `fake.lines` (raw strings) and
// `fake.requests` (parsed).

import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { mkdtemp, rm } from 'node:fs/promises';

export async function makePrivateDir() {
  // Keep the path short: Unix socket paths are limited to ~104 bytes.
  const base = os.tmpdir().length < 60 ? os.tmpdir() : '/tmp';
  return mkdtemp(path.join(base, 'pmcp-')); // created 0700
}

export async function startFakePlonk({ dir } = {}) {
  const ownDir = !dir;
  dir ??= await makePrivateDir();
  const socketPath = path.join(dir, 'plonk.sock');
  const sockets = new Set();

  const fake = {
    socketPath,
    dir,
    lines: [],
    requests: [],
    connections: 0,
    respond: (req) => ({ id: req.id, ok: true, result: {} }),
    reset() {
      this.lines.length = 0;
      this.requests.length = 0;
      this.connections = 0;
    },
    async close() {
      for (const s of sockets) s.destroy();
      await new Promise((r) => server.close(r));
      if (ownDir) await rm(dir, { recursive: true, force: true });
    },
  };

  const server = net.createServer((sock) => {
    fake.connections += 1;
    sockets.add(sock);
    sock.on('close', () => sockets.delete(sock));
    let buf = Buffer.alloc(0);
    sock.on('data', (chunk) => {
      buf = Buffer.concat([buf, chunk]);
      const nl = buf.indexOf(0x0a);
      if (nl === -1) return;
      const raw = buf.subarray(0, nl + 1).toString('utf8');
      fake.lines.push(raw);
      let req;
      try {
        req = JSON.parse(raw);
      } catch {
        req = undefined;
      }
      fake.requests.push(req);
      const reply = fake.respond(req, raw, sock);
      if (reply === null || reply === undefined) return;
      if (typeof reply === 'string' || Buffer.isBuffer(reply)) sock.write(reply);
      else sock.write(`${JSON.stringify(reply)}\n`);
    });
    sock.on('error', () => {});
  });

  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(socketPath, resolve);
  });
  return fake;
}

/** A tiny stateful Plonk: a list of boxes plus an undo stack. */
export function statefulPlonk() {
  const bodies = [];
  return (req) => {
    switch (req?.op) {
      case 'inspect':
        return { id: req.id, ok: true, result: { body_count: bodies.length } };
      case 'add_box':
        bodies.push({ origin: req.origin, size: req.size });
        return { id: req.id, ok: true, result: { body_count: bodies.length } };
      case 'undo':
        if (bodies.length === 0) return { id: req.id, ok: false, error: 'nothing to undo' };
        bodies.pop();
        return { id: req.id, ok: true, result: { body_count: bodies.length } };
      default:
        return { id: req?.id ?? '', ok: false, error: 'unknown op' };
    }
  };
}
