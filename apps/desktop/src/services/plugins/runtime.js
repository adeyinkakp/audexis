((api, now) => {
  const timers = new Map();
  let serial = 0;
  function schedule(repeat, fn, delay, args) {
    if (typeof fn !== "function") throw new TypeError("Expected a timer callback");
    if (timers.size >= 32) throw new Error("Too many plugin timers");
    const ms = Math.min(86400000, Math.max(10, Math.floor(Number(delay) || 0)));
    timers.set(++serial, { fn, args, repeat, ms, due: now() + ms });
    return serial;
  }
  globalThis.setTimeout = (fn, delay, ...args) => schedule(false, fn, delay, args);
  globalThis.setInterval = (fn, delay, ...args) => schedule(true, fn, delay, args);
  globalThis.clearTimeout = globalThis.clearInterval = id => { timers.delete(id); };

  const native = api.ipc;
  if (native) {
    async function unwrap(request) {
      const result = await request;
      if (!result.ok) throw new Error(result.error);
      return result.data;
    }
    api.ipc = {
      async connect(name) {
        const id = await unwrap(native.connect(name));
        return {
          read: (timeoutMs = 100) => unwrap(native.read(id, timeoutMs)),
          write: bytes => unwrap(native.write(id, bytes)),
          close: () => unwrap(native.close(id)),
        };
      },
    };
  }

  function earliest() {
    let first;
    for (const entry of timers) {
      if (!first || entry[1].due < first[1].due) first = entry;
    }
    return first;
  }
  return {
    delay() {
      const first = earliest();
      return first ? Math.max(0, first[1].due - now()) : -1;
    },
    fire() {
      const first = earliest();
      if (!first || first[1].due > now()) return;
      const [id, timer] = first;
      if (timer.repeat) timer.due = now() + timer.ms;
      else timers.delete(id);
      return timer.fn(...timer.args);
    },
  };
})
