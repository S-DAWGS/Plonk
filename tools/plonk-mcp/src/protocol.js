// Plonk bridge wire protocol: one UTF-8 JSON line each way, at most 64 KiB
// per line including the trailing newline.
//
//   request : {"id":"<unique string>","op":"inspect"|"add_box"|"undo", ...}
//   reply   : {"id":"<same id>","ok":true,"result":<any JSON>}
//           | {"id":"<same id>","ok":false,"error":"<message>"}

import { randomUUID } from 'node:crypto';

export const MAX_LINE_BYTES = 64 * 1024;

/** Ops that change the user's document. These are never retried. */
export const MUTATING_OPS = new Set(['add_box', 'undo']);

/** Error raised for anything that goes wrong talking to Plonk. */
export class PlonkError extends Error {
  /**
   * @param {string} message
   * @param {{kind: 'config'|'connect'|'timeout'|'protocol'|'app'|'closed', delivered: 'no'|'maybe'|'yes'}} info
   *   delivered: whether the request may have reached Plonk.
   */
  constructor(message, { kind, delivered }) {
    super(message);
    this.name = 'PlonkError';
    this.kind = kind;
    this.delivered = delivered;
  }
}

export function newRequestId() {
  return randomUUID();
}

function isFiniteTriple(v) {
  return Array.isArray(v) && v.length === 3 && v.every((n) => typeof n === 'number' && Number.isFinite(n));
}

/**
 * Build the request object for an op. Validates again here (the MCP schema
 * already did) so nothing malformed can ever reach the socket.
 */
export function buildRequest(op, args = {}, id = newRequestId()) {
  if (typeof id !== 'string' || id.length === 0) throw new TypeError('request id must be a non-empty string');
  switch (op) {
    case 'inspect':
    case 'undo':
      return { id, op };
    case 'add_box': {
      const { origin, size } = args;
      if (!isFiniteTriple(origin)) throw new TypeError('origin must be three finite numbers [x, y, z] in mm');
      if (!isFiniteTriple(size)) throw new TypeError('size must be three finite numbers [x, y, z] in mm');
      if (!size.every((n) => n > 0)) throw new TypeError('every size value must be greater than 0 mm');
      // Normalise -0 so the wire always shows plain numbers.
      const clean = (t) => t.map((n) => (Object.is(n, -0) ? 0 : n));
      return { id, op, origin: clean(origin), size: clean(size) };
    }
    default:
      throw new TypeError(`unknown op: ${op}`);
  }
}

/** Serialise a request to its wire line (JSON + "\n"), enforcing the size cap. */
export function encodeRequest(request) {
  const line = Buffer.from(`${JSON.stringify(request)}\n`, 'utf8');
  if (line.length > MAX_LINE_BYTES) {
    throw new PlonkError(`request is ${line.length} bytes; the limit is ${MAX_LINE_BYTES}`, {
      kind: 'protocol',
      delivered: 'no',
    });
  }
  return line;
}

const utf8 = new TextDecoder('utf-8', { fatal: true });

/**
 * Parse one reply line (bytes, without the trailing newline) and check it
 * answers `expectedId`. Returns the `result` value on success; throws a
 * PlonkError for malformed replies and for app errors (ok:false).
 */
export function decodeReply(lineBytes, expectedId) {
  const bad = (why) =>
    new PlonkError(`Plonk sent a malformed reply (${why})`, { kind: 'protocol', delivered: 'maybe' });

  let text;
  try {
    text = utf8.decode(lineBytes);
  } catch {
    throw bad('not valid UTF-8');
  }
  let msg;
  try {
    msg = JSON.parse(text);
  } catch {
    throw bad('not valid JSON');
  }
  if (msg === null || typeof msg !== 'object' || Array.isArray(msg)) throw bad('not a JSON object');
  if (typeof msg.id !== 'string') throw bad('missing string "id"');
  if (msg.id !== expectedId) throw bad(`reply id ${JSON.stringify(msg.id)} does not match request id`);
  if (typeof msg.ok !== 'boolean') throw bad('missing boolean "ok"');

  if (msg.ok) {
    if (!Object.prototype.hasOwnProperty.call(msg, 'result')) throw bad('"ok":true without "result"');
    return msg.result;
  }
  if (typeof msg.error !== 'string' || msg.error.trim() === '') throw bad('"ok":false without an "error" message');
  const error = msg.error.length > 2000 ? `${msg.error.slice(0, 2000)}…` : msg.error;
  throw new PlonkError(error, { kind: 'app', delivered: 'yes' });
}
