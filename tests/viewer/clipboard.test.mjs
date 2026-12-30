import assert from 'node:assert/strict';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';
import { viewerPage } from './page.mjs';

const html = viewerPage();
const fn = html.match(/^async function copyFromPhone\([^]*?^}/m)?.[0];
assert.ok(fn, 'missing copyFromPhone');

function run({ reply, write }) {
  const shown = [], written = [];
  const dialog = { open: false, showModal() { this.open = true; } }, box = { value: '', select() {} };
  const sandbox = {
    guarded: () => false, nudgeGuard() {}, tr: s => s, show: (m, k) => shown.push([m, k]), Blob, Error,
    act: async (path, body, quiet) => { assert.deepEqual([path, quiet], ['/api/clipboard', true]); return reply; },
    ClipboardItem: class { constructor(o) { this.o = o; } },
    navigator: { clipboard: write && { write: async ([i]) => { const b = await i.o['text/plain']; await write(); written.push(await b.text()); } } },
    copyDialog: dialog, copyText: box,
  };
  return runInNewContext(`${fn}\ncopyFromPhone`, sandbox)().then(() => ({ shown, written, dialog, box }));
}

test("the phone's copied text goes to the computer's clipboard and isn't shown", async () => {
  const r = await run({ reply: { ok: true, message: '验证 text' }, write: async () => {} });
  assert.deepEqual(r.written, ['验证 text']);
  assert.deepEqual(r.shown, [['已复制到电脑', undefined]]);
  assert.equal(r.dialog.open, false);
});

test('a browser that refuses the write gets a dialog with the text', async () => {
  for (const write of [undefined, async () => { throw new Error('NotAllowed'); }]) {
    const r = await run({ reply: { ok: true, message: 'abc' }, write });
    assert.equal(r.dialog.open, true);
    assert.equal(r.box.value, 'abc');
  }
});

test('nothing is written when the phone holds no text or refuses', async () => {
  const empty = await run({ reply: { ok: true, message: '' }, write: async () => {} });
  assert.deepEqual([empty.written, empty.dialog.open, empty.shown[0][1]], [[], false, 'warn']);
  const refused = await run({ reply: { ok: false, message: 'x' }, write: async () => {} });
  assert.deepEqual([refused.written, refused.dialog.open, refused.shown], [[], false, []]);
});
