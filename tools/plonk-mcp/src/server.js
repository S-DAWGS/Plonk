// MCP tool definitions for Plonk. Three tools, nothing else: no shell, no
// file access, no network listener.

import { readFileSync } from 'node:fs';
import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { z } from 'zod';
import { callPlonk as defaultCallPlonk, DEFAULT_TIMEOUT_MS } from './client.js';
import { MUTATING_OPS, PlonkError, buildRequest } from './protocol.js';

const pkg = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8'));

const mm = z.number().finite();
const xyz = (what) => z.array(mm).length(3).describe(what);

const AFTER_LOST_REPLY =
  'Do not repeat this call. Call plonk_inspect first to see whether the change happened, then decide.';

/** Turn a failure into the text the caller sees. */
export function describeFailure(op, err) {
  if (!(err instanceof PlonkError)) {
    return `Plonk ${op} failed: ${err?.message ?? String(err)}`;
  }
  if (err.kind === 'app') return `Plonk refused ${op}: ${err.message}`;
  if (err.delivered === 'no') {
    const tail = MUTATING_OPS.has(op) ? ' Nothing was sent, so the workspace was not changed.' : '';
    return `${err.message}${tail}`;
  }
  // The request may have reached Plonk but no valid reply came back.
  if (MUTATING_OPS.has(op)) {
    return `The ${op} request was sent but its reply was lost: ${err.message} Plonk may or may not have applied it. ${AFTER_LOST_REPLY}`;
  }
  return `${err.message} inspect is read-only, so it is safe to call again.`;
}

function ok(result) {
  const out = { content: [{ type: 'text', text: JSON.stringify(result) }] };
  if (result !== null && typeof result === 'object' && !Array.isArray(result)) out.structuredContent = result;
  return out;
}

function fail(text) {
  return { content: [{ type: 'text', text }], isError: true };
}

/**
 * @param {{socketPath?: string, timeoutMs?: number, callPlonk?: typeof defaultCallPlonk}} [opts]
 */
export function createPlonkServer({ socketPath, timeoutMs = DEFAULT_TIMEOUT_MS, callPlonk = defaultCallPlonk } = {}) {
  const server = new McpServer({ name: 'plonk', version: pkg.version });

  async function run(op, args) {
    let request;
    try {
      request = buildRequest(op, args);
    } catch (err) {
      return fail(`Invalid ${op} arguments: ${err.message}`);
    }
    try {
      // Exactly one attempt. Mutations are never retried here.
      return ok(await callPlonk(socketPath, request, { timeoutMs }));
    } catch (err) {
      return fail(describeFailure(op, err));
    }
  }

  server.registerTool(
    'plonk_inspect',
    {
      title: 'Inspect the Plonk workspace',
      description:
        'Read a summary of the document open in the running Plonk app (for example body_count). ' +
        'Read-only: it changes nothing. Call it before and after edits, and always after a lost reply.',
      inputSchema: {},
      annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false },
    },
    async () => run('inspect', {}),
  );

  server.registerTool(
    'plonk_add_box',
    {
      title: 'Add a box to the Plonk workspace',
      description:
        "Add a solid box to the document open in the running Plonk app. This edits the user's document. " +
        'origin is the box corner [x, y, z] and size is its lengths [x, y, z], all in millimetres; ' +
        'every size value must be greater than 0. The call is never retried; if its reply is lost, ' +
        'call plonk_inspect before trying again.',
      inputSchema: {
        origin: xyz('Box corner [x, y, z] in mm. Finite numbers.'),
        size: xyz('Box lengths [x, y, z] in mm. Finite numbers greater than 0.').refine(
          (s) => s.every((n) => n > 0),
          'every size value must be greater than 0 mm',
        ),
      },
      annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: false, openWorldHint: false },
    },
    async ({ origin, size }) => run('add_box', { origin, size }),
  );

  server.registerTool(
    'plonk_undo',
    {
      title: 'Undo the last Plonk edit',
      description:
        'Undo the most recent edit in the document open in the running Plonk app. That is whatever edit ' +
        'came last, which may be an edit the person made by hand in Plonk, not one made through these tools. ' +
        'Call plonk_inspect first if you are not sure what will be undone. Never retried; if its reply is ' +
        'lost, call plonk_inspect before doing anything else.',
      inputSchema: {},
      annotations: { readOnlyHint: false, destructiveHint: true, idempotentHint: false, openWorldHint: false },
    },
    async () => run('undo', {}),
  );

  return server;
}
