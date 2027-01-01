// Sound of the preview. A browser plays only one track of a video, so the tracks come as pieces from the window and are mixed
// here, in step with the pictures. The video itself is silent.
const PIECE = 2, AHEAD = 3;

/// The same curve as in the export: quiet sound stays as it is, and loud sound never clips.
function soften() {
  const knee = 0.8, curve = new Float32Array(4097);
  for (let i = 0; i < curve.length; i++) {
    const v = (i / 2048 - 1) * 4, a = Math.abs(v);
    curve[i] = a <= knee ? v : Math.sign(v) * (knee + (1 - knee) * Math.tanh((a - knee) / (1 - knee)));
  }
  return curve;
}

export function playback(video, address, count) {
  const ctx = new AudioContext({ sampleRate: 48000 });
  const quarter = new GainNode(ctx, { gain: 0.25 }), shaper = new WaveShaperNode(ctx, { curve: soften() }), volume = new GainNode(ctx, { gain: 0 });
  quarter.connect(shaper).connect(volume).connect(ctx.destination);
  const gains = Array.from({ length: count }, () => { const g = new GainNode(ctx); g.connect(quarter); return g; });
  const pieces = new Map();
  let run, off = 0, closed = false;

  const load = (track, n) => {
    const key = `${track}/${n}`;
    let p = pieces.get(key);
    if (!p) {
      p = fetch(`${address}/${key}`).then(r => r.ok ? r.arrayBuffer() : Promise.reject(r.status)).then(data => {
        const all = new Int16Array(data), frames = all.length / 2;
        if (!frames) return;
        const b = new AudioBuffer({ length: frames, numberOfChannels: 2, sampleRate: 48000 });
        for (const c of [0, 1]) { const to = b.getChannelData(c); for (let i = 0; i < frames; i++) to[i] = all[i * 2 + c] / 32768; }
        return b;
      }).catch(() => { pieces.delete(key); });
    } else pieces.delete(key);
    // The newest are at the end, and only a few are kept.
    pieces.set(key, p);
    while (pieces.size > count * 6) pieces.delete(pieces.keys().next().value);
    return p;
  };

  function stop() {
    if (!run) return;
    const old = run;
    run = undefined;
    for (const o of old.outs) o.gain.setTargetAtTime(0, ctx.currentTime, 0.003);
    for (const s of old.sources) s.stop(ctx.currentTime + 0.02);
  }
  /// `base` is the time of the sound card at which the video is at 0.
  function start(base) {
    stop();
    const mine = run = { base, sources: new Set(), outs: gains.map(g => { const o = new GainNode(ctx); o.connect(g); return o; }), next: undefined };
    pump(mine);
  }
  function pump(mine) {
    const now = Math.floor(Math.max(0, ctx.currentTime - mine.base) / PIECE);
    mine.next ??= now;
    for (; mine.next < now + AHEAD && mine.next * PIECE < video.duration; mine.next++) {
      const n = mine.next;
      for (let t = 0; t < count; t++) load(t, n).then(buffer => {
        if (!buffer || run !== mine) return;
        const at = mine.base + n * PIECE, late = Math.max(0, ctx.currentTime + 0.01 - at);
        if (late >= buffer.duration) return;
        const s = new AudioBufferSourceNode(ctx, { buffer });
        s.connect(mine.outs[t]);
        s.onended = () => mine.sources.delete(s);
        mine.sources.add(s);
        s.start(at + late, late);
      });
    }
  }
  // Every picture says when it is seen. The sound of that moment has to leave the sound card at the same time.
  const seen = (_, { mediaTime, expectedDisplayTime }) => {
    if (closed) return;
    video.requestVideoFrameCallback(seen);
    if (video.paused || video.seeking || ctx.state !== 'running') return;
    const { contextTime, performanceTime } = ctx.getOutputTimestamp();
    if (!performanceTime) return;
    const base = contextTime + (expectedDisplayTime - performanceTime) / 1000 - mediaTime;
    if (!run) { off = 0; return start(base); }
    // One late picture means nothing. Many in a row do.
    off = Math.abs(base - run.base) > 0.02 ? off + 1 : 0;
    if (off > 8) { off = 0; start(base); } else pump(run);
  };
  video.requestVideoFrameCallback(seen);
  const events = { play: () => ctx.resume().catch(() => {}), pause: stop, seeking: stop, waiting: stop, ended: stop, emptied: stop };
  for (const e in events) video.addEventListener(e, events[e]);
  if (!video.paused) ctx.resume().catch(() => {});

  return {
    gain: (track, v) => gains[track]?.gain.setTargetAtTime(v, ctx.currentTime, 0.01),
    volume: v => volume.gain.setTargetAtTime(v, ctx.currentTime, 0.01),
    /// For tests: how far sound and picture are apart, and what is heard before the volume
    look: () => ({ base: run?.base, sources: run?.sources.size, state: ctx.state }),
    context: ctx, mix: shaper,
    close: () => { if (closed) return; closed = true; stop(); for (const e in events) video.removeEventListener(e, events[e]); setTimeout(() => ctx.close().catch(() => {}), 50); },
  };
}
