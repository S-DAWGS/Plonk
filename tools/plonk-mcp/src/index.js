#!/usr/bin/env node
// Plonk MCP server over stdio. stdout carries MCP messages only; every log
// line goes to stderr.

import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js';
import { DEFAULT_TIMEOUT_MS } from './client.js';
import { createPlonkServer } from './server.js';

// Keep stray console output off stdout, which belongs to MCP.
for (const name of ['log', 'info', 'debug']) {
  console[name] = (...args) => console.error(...args);
}

function readTimeout() {
  const raw = process.env.PLONK_TIMEOUT_MS;
  if (raw === undefined || raw === '') return DEFAULT_TIMEOUT_MS;
  const n = Number(raw);
  if (!Number.isInteger(n) || n < 100 || n > 120_000) {
    console.error(`plonk-mcp: ignoring PLONK_TIMEOUT_MS=${JSON.stringify(raw)} (want 100–120000); using ${DEFAULT_TIMEOUT_MS}`);
    return DEFAULT_TIMEOUT_MS;
  }
  return n;
}

const socketPath = process.env.PLONK_SOCKET;
if (!socketPath) {
  console.error('plonk-mcp: PLONK_SOCKET is not set; every tool call will fail until it is.');
}

const server = createPlonkServer({ socketPath, timeoutMs: readTimeout() });
await server.connect(new StdioServerTransport());
console.error('plonk-mcp: ready on stdio');
