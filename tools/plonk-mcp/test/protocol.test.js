import { test } from 'node:test';
import assert from 'node:assert/strict';
import { MAX_LINE_BYTES, PlonkError, buildRequest, decodeReply, encodeRequest, newRequestId } from '../src/protocol.js';

test('requests match the documented wire examples exactly', () => {
  assert.equal(encodeRequest(buildRequest('inspect', {}, '1')).toString(), '{"id":"1","op":"inspect"}\n');
  assert.equal(
    encodeRequest(buildRequest('add_box', { origin: [0, 0, 0], size: [10, 20, 30] }, '2')).toString(),
    '{"id":"2","op":"add_box","origin":[0,0,0],"size":[10,20,30]}\n',
  );
  assert.equal(encodeRequest(buildRequest('undo', {}, '3')).toString(), '{"id":"3","op":"undo"}\n');
});

test('request ids are unique strings', () => {
  const ids = new Set(Array.from({ length: 1000 }, () => newRequestId()));
  assert.equal(ids.size, 1000);
  for (const id of ids) assert.equal(typeof id, 'string');
});

test('add_box validation rejects bad triples and non-positive sizes', () => {
  const good = { origin: [0, 0, 0], size: [1, 1, 1] };
  const cases = [
    { ...good, origin: [0, 0] },
    { ...good, origin: [0, 0, 0, 0] },
    { ...good, origin: [0, Number.NaN, 0] },
    { ...good, origin: [0, Infinity, 0] },
    { ...good, origin: ['0', 0, 0] },
    { ...good, size: [1, 0, 1] },
    { ...good, size: [1, -2, 1] },
    { ...good, size: [1, -Infinity, 1] },
    { ...good, size: undefined },
  ];
  for (const args of cases) assert.throws(() => buildRequest('add_box', args, 'x'), TypeError, JSON.stringify(args));
  assert.throws(() => buildRequest('explode', {}, 'x'), /unknown op/);
});

test('negative zero in origin is sent as 0', () => {
  const req = buildRequest('add_box', { origin: [-0, 1.5, -2], size: [1, 1, 1] }, 'z');
  assert.equal(JSON.stringify(req.origin), '[0,1.5,-2]');
});

test('decodeReply accepts the documented success and error shapes', () => {
  assert.deepEqual(decodeReply(Buffer.from('{"id":"1","ok":true,"result":{"body_count":1}}'), '1'), { body_count: 1 });
  assert.throws(
    () => decodeReply(Buffer.from('{"id":"1","ok":false,"error":"message"}'), '1'),
    (e) => e instanceof PlonkError && e.kind === 'app' && e.message === 'message' && e.delivered === 'yes',
  );
});

test('decodeReply rejects malformed replies', () => {
  const bad = [
    ['not json', /not valid JSON/],
    ['[1,2]', /not a JSON object/],
    ['null', /not a JSON object/],
    ['{"ok":true,"result":1}', /missing string "id"/],
    ['{"id":1,"ok":true,"result":1}', /missing string "id"/],
    ['{"id":"other","ok":true,"result":1}', /does not match/],
    ['{"id":"1","result":1}', /missing boolean "ok"/],
    ['{"id":"1","ok":"yes","result":1}', /missing boolean "ok"/],
    ['{"id":"1","ok":true}', /without "result"/],
    ['{"id":"1","ok":false}', /without an "error"/],
    ['{"id":"1","ok":false,"error":"  "}', /without an "error"/],
  ];
  for (const [line, re] of bad) {
    assert.throws(
      () => decodeReply(Buffer.from(line), '1'),
      (e) => e instanceof PlonkError && e.kind === 'protocol' && re.test(e.message),
      line,
    );
  }
  assert.throws(() => decodeReply(Buffer.from([0x7b, 0xff, 0x7d]), '1'), /not valid UTF-8/);
});

test('oversized requests are refused before sending', () => {
  const huge = { id: 'x'.repeat(MAX_LINE_BYTES), op: 'inspect' };
  assert.throws(() => encodeRequest(huge), (e) => e instanceof PlonkError && e.delivered === 'no');
});
