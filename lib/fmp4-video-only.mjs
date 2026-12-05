// Strip the audio track out of the SDK's fragmented MP4, leaving a video-only stream.
//
// Why: eufy audio is timestamped by network arrival, with 50–300 ms gaps between fragments. In a
// browser MediaSource the audio track is the playback clock, so Chrome holds back video frames to
// stay in sync with that jittery clock — measured ~4–7 fps rendered instead of the camera's 15.
// The same stream with the audio track removed plays at the full 15 fps.
//
// Assumes the layout the SDK's muxer produces: one trun per traf, tfhd default-base-is-moof,
// explicit per-sample sizes. Anything else is passed through unchanged.

function* boxes(buf, start, end) {
  let off = start;
  while (off + 8 <= end) {
    const size = buf.readUInt32BE(off);
    if (size < 8 || off + size > end) return;
    yield { type: buf.toString("latin1", off + 4, off + 8), start: off, body: off + 8, end: off + size };
    off += size;
  }
}

function box(type, ...children) {
  const size = 8 + children.reduce((n, c) => n + c.length, 0);
  const head = Buffer.alloc(8);
  head.writeUInt32BE(size, 0);
  head.write(type, 4, "latin1");
  return Buffer.concat([head, ...children]);
}

function trakInfo(buf, trak) {
  let id, handler;
  const walk = (s, e) => {
    for (const b of boxes(buf, s, e)) {
      if (b.type === "tkhd") id = buf.readUInt32BE(b.body + (buf[b.body] === 1 ? 20 : 12));
      else if (b.type === "hdlr") handler = buf.toString("latin1", b.body + 8, b.body + 12);
      else if (b.type === "mdia") walk(b.body, b.end);
    }
  };
  walk(trak.body, trak.end);
  return { id, handler };
}

/**
 * @param {Buffer} init ftyp+moov
 * @returns {{ init: Buffer, videoTrackId: number } | null} null when there is nothing to strip
 */
export function videoOnlyInit(init) {
  const top = [...boxes(init, 0, init.length)];
  const moov = top.find((b) => b.type === "moov");
  if (!moov) return null;
  let videoTrackId;
  let dropped = false;
  const moovChildren = [];
  for (const b of boxes(init, moov.body, moov.end)) {
    if (b.type === "trak") {
      const { id, handler } = trakInfo(init, b);
      if (handler === "vide") videoTrackId = id;
      else {
        dropped = true;
        continue;
      }
    }
    moovChildren.push(b);
  }
  if (!dropped || videoTrackId === undefined) return null;

  const parts = moovChildren.map((b) => {
    if (b.type !== "mvex") return init.subarray(b.start, b.end);
    const kept = [...boxes(init, b.body, b.end)]
      .filter((c) => c.type !== "trex" || init.readUInt32BE(c.body + 4) === videoTrackId)
      .map((c) => init.subarray(c.start, c.end));
    return box("mvex", ...kept);
  });
  const out = top.map((b) => (b.type === "moov" ? box("moov", ...parts) : init.subarray(b.start, b.end)));
  return { init: Buffer.concat(out), videoTrackId };
}

/**
 * @param {Buffer} data one or more moof+mdat pairs
 * @param {number} videoTrackId
 * @returns {Buffer}
 */
export function videoOnlyFragment(data, videoTrackId) {
  const out = [];
  const top = [...boxes(data, 0, data.length)];
  for (let i = 0; i < top.length; i++) {
    const moof = top[i];
    const mdat = top[i + 1];
    if (moof.type !== "moof" || mdat?.type !== "mdat") {
      out.push(data.subarray(moof.start, moof.end));
      continue;
    }
    i++;
    const converted = convertPair(data, moof, mdat, videoTrackId);
    out.push(converted ?? data.subarray(moof.start, mdat.end));
  }
  return Buffer.concat(out);
}

function convertPair(buf, moof, mdat, videoTrackId) {
  let mfhd, traf;
  for (const b of boxes(buf, moof.body, moof.end)) {
    if (b.type === "mfhd") mfhd = b;
    else if (b.type === "traf") {
      const tfhd = [...boxes(buf, b.body, b.end)].find((c) => c.type === "tfhd");
      if (tfhd && buf.readUInt32BE(tfhd.body + 4) === videoTrackId) traf = b;
    }
  }
  if (!mfhd || !traf) return null;

  const trafCopy = Buffer.from(buf.subarray(traf.start, traf.end));
  const truns = [...boxes(trafCopy, 8, trafCopy.length)].filter((c) => c.type === "trun");
  const tfhd = [...boxes(trafCopy, 8, trafCopy.length)].find((c) => c.type === "tfhd");
  if (truns.length !== 1 || !(trafCopy.readUInt32BE(tfhd.body) & 0x020000)) return null;
  const trun = truns[0];
  const flags = trafCopy.readUInt32BE(trun.body) & 0xffffff;
  if (!(flags & 0x1) || !(flags & 0x200)) return null;

  // Sum the video sample sizes to find the video bytes inside mdat.
  const count = trafCopy.readUInt32BE(trun.body + 4);
  let o = trun.body + 12 + (flags & 0x4 ? 4 : 0);
  let bytes = 0;
  for (let s = 0; s < count; s++) {
    if (flags & 0x100) o += 4;
    bytes += trafCopy.readUInt32BE(o);
    o += 4;
    if (flags & 0x400) o += 4;
    if (flags & 0x800) o += 4;
  }
  const oldOffset = trafCopy.readInt32BE(trun.body + 8);
  const videoBytes = buf.subarray(moof.start + oldOffset, moof.start + oldOffset + bytes);
  if (videoBytes.length !== bytes) return null;

  const newMoofSize = 8 + (mfhd.end - mfhd.start) + trafCopy.length;
  trafCopy.writeInt32BE(newMoofSize + 8, trun.body + 8); // data starts right after the new mdat header
  return Buffer.concat([box("moof", buf.subarray(mfhd.start, mfhd.end), trafCopy), box("mdat", videoBytes)]);
}
