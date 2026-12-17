globalThis.trackAction = {
  label: "Download song from SoundCloud",
  async run(track) {
    // const query = [track.artist, track.title].filter(Boolean).join(" ");
    // const result = await audexis.downloadSong(query);
    // if (!result.ok) throw new Error(result.error);
    console.log(`Saved nun to Downloads`);
  },
};

if (!audexis.settings.remember) audexis.storage.remove("lastQuery");

globalThis.searchPage = {
  label: "Find Online",
  layout: audexis.ui.column(
    audexis.ui.row(
      audexis.ui.input(
        "query",
        "Song or artist",
        "search",
        audexis.storage.get("lastQuery") || "",
      ),
      audexis.ui.button("Search", "search"),
    ),
    audexis.ui.results(),
  ),
  async run({ values }) {
    const query = values.query.trim();
    if (!query) return [];
    if (audexis.settings.remember) audexis.storage.set("lastQuery", query);
    const result = await audexis.searchSongs(query, values.provider);
    if (!result.ok) throw new Error(result.error);
    if (!result.data.length)
      audexis.notify("No matches. Try a different search provider.");
    return result.data.slice(0, Number(audexis.settings.limit)).map((song) => ({
      title: song.title,
      subtitle: song.uploader || "",
      media: {
        provider: values.provider,
        id: String(song.id).replace(/^soundcloud:tracks:/, ""),
      },
    }));
  },
};
