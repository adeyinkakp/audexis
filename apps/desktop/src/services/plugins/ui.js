audexis.ui = Object.freeze({
  column: (...children) => ({ type: "column", children }),
  row: (...children) => ({ type: "row", children }),
  text: (text) => ({ type: "text", text }),
  input: (name, placeholder = "", submit = null, value = "") => ({
    type: "input",
    name,
    placeholder,
    submit,
    value,
  }),
  card: (...children) => ({ type: "card", children }),
  dropdown: (name, options, value = options[0]) => ({
    type: "dropdown",
    name,
    options,
    value,
  }),
  toggle: (name, label, checked = false) => ({
    type: "toggle",
    name,
    label,
    checked,
  }),
  progress: (value) => ({ type: "progress", value }),
  image: (data, size = 64) => ({ type: "image", data, size }),
  button: (label, action) => ({ type: "button", label, action }),
  results: () => ({ type: "results" }),
});

((log, initial, save) => {
  delete globalThis.__log;
  delete globalThis.__data;
  delete globalThis.__save;
  const format = (v) =>
    typeof v === "string" ? v : (JSON.stringify(v) ?? String(v));
  globalThis.console = Object.freeze(
    Object.fromEntries(
      ["log", "info", "warn", "error"].map((level) => [
        level,
        (...args) => log(level, args.map(format).join(" ")),
      ]),
    ),
  );
  Object.freeze(audexis.settings);
  let data = Object.assign(Object.create(null), initial);
  const update = (key, value) => {
    if (typeof key !== "string" || !key || key.length > 128)
      throw Error("Invalid storage key");
    const next = Object.assign(Object.create(null), data);
    if (value === undefined) {
      if (!(key in data)) return;
      delete next[key];
    } else next[key] = value;
    const json = JSON.stringify(next);
    save(json);
    data = Object.assign(Object.create(null), JSON.parse(json));
  };
  audexis.storage = Object.freeze({
    get: (key) =>
      data[key] === undefined
        ? undefined
        : JSON.parse(JSON.stringify(data[key])),
    set: update,
    remove: (key) => update(key, undefined),
    clear: () => {
      save("{}");
      data = Object.create(null);
    },
  });
})(__log, __data, __save);
