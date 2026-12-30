/* ================================================================
 * 声音：/audio 是一段段 Opus（2 字节长度 + 20 毫秒），手机安静时不发。浏览器要等用户点过才让出声，所以默认关着
 * ================================================================ */
const SOUND_LEAD = 0.12, SOUND_LEAD_MAX = 0.36, SOUND_MAX = 0.6;   // 秒：先攒这么多再播，断一次多攒一点；积得比 MAX 多就丢，免得声音越来越晚
const soundBtn = $('#sound-btn');
let sound = null;
function renderSound() {
  soundBtn.hidden = S.mode === 'demo' || !S.hidCapable || typeof AudioDecoder !== 'function';
  soundBtn.setAttribute('aria-pressed', String(!!sound));
  const label = sound ? tr('关掉声音') : tr('打开声音');
  soundBtn.title = label; soundBtn.setAttribute('aria-label', label);
  soundBtn.innerHTML = `<span class="ic">${icon(sound ? 'sound' : 'muted')}</span>`;
}
function stopSound() {
  const s = sound;
  sound = null;
  if (s) { s.stop.abort(); s.ctx.close().catch(() => {}); }
  renderSound();
}
/* 下一段从什么时候播：断过就重新攒一点，积多了返回 null（丢掉这段） */
function soundAt(now, next, lead) {
  if (next < now + 0.01) return now + lead;
  return next > now + SOUND_MAX ? null : next;
}
async function playSound(s) {
  let next = 0, ts = 0, lead = SOUND_LEAD;
  const decoder = new AudioDecoder({
    output: a => {
      const now = s.ctx.currentTime, at = soundAt(now, next, lead);
      // 刚播完就接不上，是线路抖；隔了很久才来的是手机刚才安静
      if (next && next < now && now - next < 0.4) lead = Math.min(lead + 0.08, SOUND_LEAD_MAX);
      if (at !== null && sound === s) {
        const buf = s.ctx.createBuffer(a.numberOfChannels, a.numberOfFrames, a.sampleRate);
        for (let c = 0; c < a.numberOfChannels; c++) a.copyTo(buf.getChannelData(c), { planeIndex: c, format: 'f32-planar' });
        const src = s.ctx.createBufferSource();
        src.buffer = buf; src.connect(s.ctx.destination); src.start(at);
        next = at + buf.duration;
      }
      a.close();
    },
    error: () => {},
  });
  decoder.configure({ codec: 'opus', sampleRate: 48000, numberOfChannels: 2 });
  const udid = S.udid, one = new AbortController(), end = () => one.abort();
  s.stop.signal.addEventListener('abort', end);
  try {
    const r = await fetch(`/audio?udid=${encodeURIComponent(udid)}${lowBandwidthOn() ? '&low=1' : ''}`, { signal: one.signal, headers: { 'X-Ictl-Lang': LANG } });
    if (r.status === 404) return false;
    if (!r.ok || !r.body) return true;
    const reader = r.body.getReader();
    let rest = new Uint8Array(0);
    while (decoder.state === 'configured' && S.udid === udid) {
      const { done, value } = await reader.read();
      if (done) break;
      const got = new Uint8Array(rest.length + value.length);
      got.set(rest); got.set(value, rest.length);
      let at = 0;
      while (got.length - at >= 2) {
        const len = got[at] << 8 | got[at + 1];
        if (got.length - at - 2 < len) break;
        if (len) { decoder.decode(new EncodedAudioChunk({ type: 'key', timestamp: ts, data: got.subarray(at + 2, at + 2 + len) })); ts += 20000; }
        at += 2 + len;
      }
      rest = got.slice(at);
    }
  } catch { /* 断了：外面重连 */ } finally {
    s.stop.signal.removeEventListener('abort', end);
    one.abort();
    if (decoder.state !== 'closed') decoder.close();
  }
  return true;
}
soundBtn.addEventListener('click', async () => {
  if (sound) { stopSound(); return; }
  const s = sound = { ctx: new AudioContext({ sampleRate: 48000, latencyHint: 'interactive' }), stop: new AbortController() };
  s.ctx.resume().catch(() => {});
  renderSound();
  while (sound === s) {
    if (!await playSound(s)) { if (sound === s) { stopSound(); show(tr('这台电脑不能传声音'), 'warn'); } return; }
    await new Promise(r => setTimeout(r, 1500));
  }
});
renderSound();
