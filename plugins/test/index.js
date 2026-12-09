globalThis.trackAction = {
  label: "Download song from SoundCloud",
  async run(track) {
    // const query = [track.artist, track.title].filter(Boolean).join(" ");
    // const result = await audexis.downloadSong(query);
    // if (!result.ok) throw new Error(result.error);
    console.log(`Saved nun to Downloads`);
  },
};

globalThis.searchPage = {
  label: "Find Online",

  layout: audexis.ui.column(
    audexis.ui.row(
      audexis.ui.input("query", "Song or artist", "search"),
      audexis.ui.button("Search", "search"),
    ),
    audexis.ui.results(),
  ),
  async run({ values }) {
    const query = values.query.trim();
    if (!query) return [];
    const result = await audexis.searchSongs(query, values.provider);
    if (!result.ok) throw new Error(result.error);
    return result.data.map((song) => ({
      title: song.title,
      subtitle: song.uploader || "",
      media: {
        provider: values.provider,
        id: String(song.id).replace(/^soundcloud:tracks:/, ""),
      },
    }));
  },
};
