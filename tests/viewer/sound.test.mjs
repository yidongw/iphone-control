import assert from 'node:assert/strict';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';
import { viewerPage } from './page.mjs';

const html = viewerPage();
const grab = re => { const m = html.match(re); assert.ok(m, `missing ${re}`); return m[0]; };
const constants = grab(/^const SOUND_LEAD = .*$/m);
const soundAt = runInNewContext(`${constants}\n${grab(/^function soundAt\([^]*?^}/m)}\nsoundAt`);

test('sound packets play one after another, start again after a gap, and are dropped when too many wait', () => {
  assert.equal(soundAt(10, 10.2, 0.12), 10.2);
  assert.equal(soundAt(10, 9, 0.12), 10.12);
  assert.equal(soundAt(10, 0, 0.3), 10.3);
  assert.equal(soundAt(10, 10.7, 0.12), null);
});

/** Splits what /audio sends whatever the chunks are cut like; the empty packets that keep it alive aren't decoded */
test('playSound reads packets across chunk borders and ends when the device changes', async () => {
  const wire = Uint8Array.from([0, 3, 1, 2, 3, 0, 0, 0, 2, 4, 5, 0, 1, 6]);
  const S = { udid: 'a b' };
  const decoded = [], asked = [];
  let sent = 0;
  const sandbox = {
    S, LANG: 'zh', lowBandwidthOn: () => true, sound: null, AbortController, Uint8Array, encodeURIComponent, String,
    EncodedAudioChunk: class { constructor(o) { this.data = Array.from(o.data); this.timestamp = o.timestamp; } },
    AudioDecoder: class {
      state = 'unconfigured';
      configure(c) { assert.equal(c.codec, 'opus'); this.state = 'configured'; }
      decode(c) { decoded.push(c); }
      close() { this.state = 'closed'; }
    },
    fetch: async url => {
      asked.push(url);
      return { ok: true, status: 200, body: { getReader: () => ({ read: async () => {
        if (sent >= wire.length) { S.udid = 'other'; return { done: false, value: new Uint8Array(0) }; }
        return { done: false, value: wire.slice(sent, sent += 3) };
      } }) } };
    },
  };
  const play = runInNewContext(`${constants}\n${grab(/^function soundAt\([^]*?^}/m)}\n${grab(/^async function playSound\([^]*?^}/m)}\nplaySound`, sandbox);
  assert.equal(await play({ stop: new AbortController(), ctx: { currentTime: 0 } }), true);
  assert.deepEqual(decoded.map(c => c.data), [[1, 2, 3], [4, 5], [6]]);
  assert.deepEqual(decoded.map(c => c.timestamp), [0, 20000, 40000]);
  assert.deepEqual(asked, ['/audio?udid=a%20b&low=1']);
});
