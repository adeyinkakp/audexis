// shout out gtt
const { createHash } = require("node:crypto");
const {
  lstatSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} = require("node:fs");
const { join } = require("node:path");

const root = join(__dirname, "..", "..", "plugins");
const validName = /^[a-z0-9][a-z0-9_-]{0,63}$/;
const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
const entries = [];
const ids = new Set();

for (const folder of readdirSync(root).sort()) {
  if (folder.startsWith(".")) continue;
  const dir = join(root, folder);
  const stat = lstatSync(dir);
  if (stat.isSymbolicLink()) throw new Error(`Linked plugin entry: ${dir}`);
  if (!stat.isDirectory()) continue;
  if (!validName.test(folder)) throw new Error(`Invalid plugin folder: ${dir}`);

  const digest = createHash("sha256");
  const [manifest, readme, code] = [
    "manifest.json",
    "README.md",
    "index.js",
  ].map((name) => {
    const path = join(dir, name);
    if (!lstatSync(path, { throwIfNoEntry: false })?.isFile()) {
      throw new Error(`Missing or linked plugin file: ${path}`);
    }
    const bytes = readFileSync(path);
    const length = Buffer.alloc(8);
    length.writeBigUInt64BE(BigInt(bytes.length));
    digest.update(length).update(bytes);
    return utf8.decode(bytes);
  });

  const { id, description } = JSON.parse(manifest);
  if (typeof id !== "string" || !validName.test(id) || ids.has(id)) {
    throw new Error(`Invalid or duplicate plugin ID: ${id}`);
  }
  ids.add(id);
  if (!readme.trim() || !code.trim())
    throw new Error(`Empty README or code in ${dir}`);
  entries.push({
    folder,
    description,
    manifest,
    readme,
    sha256: digest.digest("hex"),
  });
}

const target = join(root, "registry.json");
const content = Buffer.from(JSON.stringify(entries, null, 2) + "\n");
if (process.argv.includes("--check")) {
  if (!content.equals(readFileSync(target))) {
    console.error("?");
    process.exitCode = 1;
  }
} else {
  writeFileSync(target, content);
}
