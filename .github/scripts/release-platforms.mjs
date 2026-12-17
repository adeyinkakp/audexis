export const linuxTargets = [
  "x86_64-unknown-linux-gnu",
  "aarch64-unknown-linux-gnu",
];

export function releaseAssets(files) {
  for (const arch of ["x64", "arm64"]) {
    for (const format of ["deb", "rpm", "tar.gz"]) {
      const file = `audexis-${arch}.${format}`;
      if (!files.includes(file) || !files.includes(`${file}.sig`)) {
        throw new Error(`Missing Linux package or signature for ${file}`);
      }
    }
  }
  return [
    [
      /\.app\.tar\.gz$/,
      ["macos-aarch64", "macos-x86_64", "darwin-aarch64", "darwin-x86_64"],
      "app",
    ],
    [/\.exe$/, ["windows-x86_64"], "nsis"],
  ].map(([pattern, names, format]) => {
    const matches = files.filter((name) => pattern.test(name));
    if (matches.length !== 1) {
      throw new Error(
        `Expected exactly one release asset for ${names.join(", ")}; found ${matches.length}`,
      );
    }
    return { file: matches[0], names, format };
  });
}
