// One-shot Unix socket client for the Plonk bridge.
// Each call opens one connection, writes one request line, reads one reply
// line, then closes. It never retries.

import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { lstat, stat } from 'node:fs/promises';
import { MAX_LINE_BYTES, PlonkError, decodeReply, encodeRequest } from './protocol.js';

export const DEFAULT_TIMEOUT_MS = 10_000;
// macOS sockaddr_un.sun_path is 104 bytes including the terminating NUL.
const MAX_SOCKET_PATH_BYTES = 103;

/**
 * Where Plonk listens when Live control is turned on in its Settings.
 * Must match fixed_path() in crates/cad-view/src/live_control.rs.
 */
export function defaultSocketPath({ platform = process.platform, home = os.homedir(), env = process.env } = {}) {
  const data = platform === 'darwin'
    ? path.join(home, 'Library', 'Application Support')
    : env.XDG_DATA_HOME || path.join(home, '.local', 'share');
  return path.join(data, 'Plonk', 'live', 'plonk.sock');
}

const configError = (message) => new PlonkError(message, { kind: 'config', delivered: 'no' });

/**
 * Check PLONK_SOCKET before connecting: absolute path, short enough, a socket
 * owned by this user, in a directory owned by this user that nobody else can
 * write to (so another account cannot plant a fake Plonk).
 */
export async function checkSocketPath(socketPath) {
  if (typeof socketPath !== 'string' || socketPath.trim() === '') {
    throw configError('PLONK_SOCKET is not set. Set it to the absolute path of the socket the running Plonk app opened.');
  }
  if (!path.isAbsolute(socketPath)) {
    throw configError(`PLONK_SOCKET must be an absolute path, got ${JSON.stringify(socketPath)}.`);
  }
  if (Buffer.byteLength(socketPath, 'utf8') > MAX_SOCKET_PATH_BYTES) {
    throw configError(`PLONK_SOCKET is longer than ${MAX_SOCKET_PATH_BYTES} bytes, which Unix sockets do not allow.`);
  }

  let info;
  try {
    info = await lstat(socketPath);
  } catch (err) {
    if (err.code === 'ENOENT') {
      throw new PlonkError(
        `No Plonk socket at ${socketPath}. Open Plonk and turn on Live control in its Settings.`,
        { kind: 'connect', delivered: 'no' },
      );
    }
    throw configError(`Cannot read PLONK_SOCKET (${err.code ?? err.message}).`);
  }
  if (!info.isSocket()) throw configError(`PLONK_SOCKET (${socketPath}) is not a Unix socket.`);

  const uid = typeof process.getuid === 'function' ? process.getuid() : null;
  if (uid !== null && info.uid !== uid) throw configError('The Plonk socket is owned by another user; refusing to use it.');

  const dir = path.dirname(socketPath);
  let dirInfo;
  try {
    dirInfo = await stat(dir);
  } catch (err) {
    throw configError(`Cannot read the socket's directory (${err.code ?? err.message}).`);
  }
  if (uid !== null && dirInfo.uid !== uid) {
    throw configError(`The socket's directory ${dir} is owned by another user; refusing to use it.`);
  }
  if ((dirInfo.mode & 0o022) !== 0) {
    throw configError(
      `The socket's directory ${dir} can be written by other users; use Plonk's private socket directory instead.`,
    );
  }
}

/**
 * Send one request and wait for its reply.
 * @param {string} socketPath
 * @param {object} request  built by buildRequest()
 * @param {{timeoutMs?: number}} [opts]
 * @returns {Promise<unknown>} the reply's `result`
 */
export async function callPlonk(socketPath, request, { timeoutMs = DEFAULT_TIMEOUT_MS } = {}) {
  await checkSocketPath(socketPath);
  const line = encodeRequest(request);

  return new Promise((resolve, reject) => {
    let connected = false;
    let settled = false;
    const chunks = [];
    let received = 0;

    const sock = net.createConnection({ path: socketPath });

    const finish = (err, value) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      sock.destroy();
      if (err) reject(err);
      else resolve(value);
    };

    const timer = setTimeout(() => {
      finish(
        new PlonkError(
          connected
            ? `Plonk did not reply within ${timeoutMs} ms.`
            : `Could not connect to Plonk within ${timeoutMs} ms.`,
          { kind: 'timeout', delivered: connected ? 'maybe' : 'no' },
        ),
      );
    }, timeoutMs);

    sock.on('connect', () => {
      connected = true;
      sock.write(line);
    });

    sock.on('data', (chunk) => {
      const nl = chunk.indexOf(0x0a);
      const take = nl === -1 ? chunk : chunk.subarray(0, nl);
      received += take.length;
      // The reply line plus its newline must fit in MAX_LINE_BYTES.
      if (received + 1 > MAX_LINE_BYTES) {
        finish(
          new PlonkError(`Plonk's reply is longer than ${MAX_LINE_BYTES} bytes.`, {
            kind: 'protocol',
            delivered: 'maybe',
          }),
        );
        return;
      }
      chunks.push(take);
      if (nl === -1) return;
      try {
        finish(null, decodeReply(Buffer.concat(chunks), request.id));
      } catch (err) {
        finish(err);
      }
    });

    sock.on('end', () => {
      finish(
        new PlonkError('Plonk closed the connection without a complete reply line.', {
          kind: 'closed',
          delivered: 'maybe',
        }),
      );
    });

    sock.on('error', (err) => {
      if (!connected) {
        const why =
          err.code === 'ECONNREFUSED'
            ? 'nothing is listening (Plonk may have quit and left a stale socket)'
            : (err.code ?? err.message);
        finish(new PlonkError(`Could not connect to Plonk at ${socketPath}: ${why}.`, { kind: 'connect', delivered: 'no' }));
      } else {
        finish(
          new PlonkError(`Connection to Plonk failed: ${err.code ?? err.message}.`, {
            kind: 'closed',
            delivered: 'maybe',
          }),
        );
      }
    });

    sock.on('close', () => {
      finish(
        new PlonkError('Plonk closed the connection without a complete reply line.', {
          kind: 'closed',
          delivered: connected ? 'maybe' : 'no',
        }),
      );
    });
  });
}
