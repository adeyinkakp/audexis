const applicationId =
  audexis.settings.applicationId.trim() || "1582223022037934132";
if (
  applicationId &&
  (!/^[1-9][0-9]{16,19}$/.test(applicationId) ||
    BigInt(applicationId) > 18446744073709551615n)
) {
  throw new Error("enter discord id or leave blank");
}
if (!applicationId)
  console.info(
    "Set the Discord Application ID in the plugin preferences to start sharing.",
  );

const HANDSHAKE = 0,
  FRAME = 1,
  CLOSE = 2,
  PING = 3,
  PONG = 4;
let track,
  playback,
  socket,
  timer,
  ready = false;
let pending = new Uint8Array(0);
let handshakeDeadline,
  lastActivity,
  nonce = 0;
let cover, lookupTimer;
const covers = new Map();
const updates = [];

async function send(op, body) {
  const payload =
    body instanceof ArrayBuffer
      ? body
      : audexis.binary.encode(JSON.stringify(body));
  const packet = new ArrayBuffer(8 + payload.byteLength);
  const header = new DataView(packet);
  header.setUint32(0, op, true);
  header.setUint32(4, payload.byteLength, true);
  new Uint8Array(packet, 8).set(new Uint8Array(payload));
  await socket.write(packet);
}

async function connect() {
  for (let i = 0; i < 10; i++) {
    try {
      socket = await audexis.ipc.connect("discord-ipc-" + i);
      break;
    } catch (_) {}
  }
  if (!socket) throw new Error("Discord desktop unavailable");
  await send(HANDSHAKE, { v: 1, client_id: applicationId });
  handshakeDeadline = Date.now() + 5000;
}

async function receive(chunk) {
  const bytes = new Uint8Array(pending.length + chunk.byteLength);
  bytes.set(pending);
  bytes.set(new Uint8Array(chunk), pending.length);
  const header = new DataView(bytes.buffer);
  let offset = 0;
  while (bytes.length - offset >= 8) {
    const op = header.getUint32(offset, true);
    const length = header.getUint32(offset + 4, true);
    if (length > 1024 * 1024) throw new Error("Oversized frame");
    const end = offset + 8 + length;
    if (end > bytes.length) break;
    const payload = bytes.buffer.slice(offset + 8, end);
    offset = end;
    if (op === CLOSE) throw new Error("Discord closed the connection");
    if (op === PING) await send(PONG, payload);
    if (op === FRAME) {
      const message = JSON.parse(audexis.binary.decode(payload));
      if (message.evt === "READY") ready = true;
      if (message.evt === "ERROR")
        throw new Error("Discord err " + message.data?.code);
    }
  }
  pending = bytes.slice(offset);
}

function clock(ms) {
  const seconds = Math.floor(ms / 1000);
  return Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");
}

function artworkKey() {
  if (
    !audexis.settings.showArtwork ||
    !track?.artist ||
    track.artist === "Unknown artist"
  )
    return;
  return JSON.stringify([track.artist, track.album || track.title]);
}

async function lookupArtwork() {
  lookupTimer = undefined;
  const key = artworkKey();
  if (!key || !socket || !ready || covers.has(key)) return;
  try {
    const term = encodeURIComponent(
      [track.artist, track.album || track.title].join(" "),
    );
    const entity = track.album ? "album" : "song";
    const result = await audexis.fetch(
      "https://itunes.apple.com/search?media=music&entity=" +
        entity +
        "&limit=15&term=" +
        term,
      { timeoutMs: 1800 },
    );
    if (!result.ok) throw new Error("catalog unavailable");
    const normalize = (text) =>
      (text || "")
        .toLowerCase()
        .replace(/\s*-\s*(single|ep)$/, "")
        .replace(/[^\p{L}\p{N}]/gu, "");
    const match = result.data.results.find(
      (item) =>
        normalize(item.artistName) === normalize(track.artist) &&
        normalize(track.album ? item.collectionName : item.trackName) ===
          normalize(track.album || track.title) &&
        /^https:\/\/[a-z0-9.-]+\.mzstatic\.com\//i.test(item.artworkUrl100),
    );
    cover = match?.artworkUrl100.replace("100x100bb", "600x600bb");
    if (covers.size >= 64) covers.delete(covers.keys().next().value);
    covers.set(key, cover);
    if (cover) await sync();
  } catch (error) {
    console.warn("Discord cover lookup failed: " + error.message);
  }
}

function activity() {
  if (!track?.title || !playback || playback.status === "stopped") return null;
  const { status, sampledAtMs, positionMs, durationMs } = playback;
  const artist = track.artist === "Unknown artist" ? "" : track.artist;
  const shorten = (value) => Array.from(value).slice(0, 128).join("");
  const paused = status === "paused";
  const progress =
    clock(positionMs) + (durationMs ? " / " + clock(durationMs) : "");
  const state = [
    paused && "Paused at " + progress,
    artist,
    audexis.settings.showAlbum && track.album,
  ]
    .filter(Boolean)
    .join(" · ");
  const result = {
    type: 2,
    details: shorten(track.title),
    state: state ? shorten(state) : undefined,
  };
  if (!paused) {
    const start = Math.round((sampledAtMs - positionMs) / 1000);
    result.timestamps = { start };
    if (durationMs > 0)
      result.timestamps.end =
        start + Math.max(1, Math.round(durationMs / 1000));
  }
  if (cover)
    result.assets = {
      large_image: cover,
      large_text: shorten(
        (audexis.settings.showAlbum && track.album) || track.title,
      ),
    };
  return result;
}

async function disconnect() {
  const old = socket;
  socket = lastActivity = undefined;
  ready = false;
  clearTimeout(lookupTimer);
  lookupTimer = undefined;
  pending = new Uint8Array(0);
  if (old) await old.close();
}

async function sync() {
  clearTimeout(timer);
  if (!applicationId) return;
  const desired = activity();
  if (!desired && !socket) return;
  try {
    if (!socket) await connect();
    const chunk = await socket.read(5);
    if (chunk) await receive(chunk);
    if (!ready && Date.now() >= handshakeDeadline)
      throw new Error("Discord handshake timed out");
    const key = JSON.stringify(desired);
    const now = Date.now();
    while (updates.length && now - updates[0] >= 20000) updates.shift();
    if (ready && key !== lastActivity && (!desired || updates.length < 5)) {
      await send(FRAME, {
        cmd: "SET_ACTIVITY",
        args: { pid: audexis.processId, activity: desired },
        nonce: String(++nonce),
      });
      lastActivity = key;
      updates.push(now);
      const artKey = artworkKey();
      if (desired && artKey && !covers.has(artKey) && !lookupTimer) {
        lookupTimer = setTimeout(lookupArtwork, 350);
      }
    }
    if (!desired) return await disconnect();
    timer = setTimeout(sync, ready ? 1000 : 100);
  } catch (error) {
    await disconnect();
    console.warn("Discord presence: " + error.message);
    if (desired) timer = setTimeout(sync, 15000);
  }
}

globalThis.pluginEvents = {
  trackChanged(value) {
    clearTimeout(lookupTimer);
    lookupTimer = undefined;
    track = value.id == null ? null : value;
    cover = covers.get(artworkKey());
    playback = undefined;
    if (!track) return sync();
    clearTimeout(timer);
  },
  playbackChanged(value) {
    playback = value;
    return sync();
  },
};
