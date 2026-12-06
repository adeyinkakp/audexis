const url =
  "https://github.com/prof3ssorSt3v3/media-sample-files/raw/refs/heads/master/hal-9000.mp3";

const urlNoPerms = "https://example.com/fakeurl";
globalThis.trackAction = {
  label: "TEst download",
  async run() {
    const saved = await audexis.download(url);
    const noSave = await audexis.download(urlNoPerms);
    console.log(JSON.stringify(saved));
    console.log(JSON.stringify(noSave));
  },
};
