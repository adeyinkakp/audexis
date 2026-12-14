use sha2::{Digest, Sha256};
use std::{fs::File, path::Path};
use symphonia::core::{formats::TrackType, io::MediaSourceStream};

pub fn audio_sha256(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let before = file.metadata().ok()?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut reader = symphonia::default::get_probe()
        .probe(
            &Default::default(),
            stream,
            Default::default(),
            Default::default(),
        )
        .ok()?;

    if reader
        .tracks()
        .iter()
        .filter(|t| t.codec_params.as_ref().is_some_and(|c| c.is_audio()))
        .count()
        != 1
    {
        return None;
    }
    let track = reader.default_track(TrackType::Audio)?;
    let id = track.id;
    let params = track.codec_params.as_ref()?.audio()?;
    let mut hash = Sha256::new();
    // :)
    hash.update(b"audexis:encoded-audio:v1\0");
    hash.update(params.codec.to_string().as_bytes());
    hash.update([0]);
    hash.update(params.sample_rate.unwrap_or_default().to_be_bytes());
    hash.update(params.bits_per_sample.unwrap_or_default().to_be_bytes());
    hash.update((params.channels.as_ref().map_or(0, |c| c.count()) as u32).to_be_bytes());
    let setup = params.extra_data.as_deref().unwrap_or_default();
    hash.update((setup.len() as u64).to_be_bytes());
    hash.update(setup);
    let mut has_audio = false;
    while let Some(packet) = reader.next_packet().ok()? {
        if packet.track_id == id && !packet.data.is_empty() {
            hash.update(&packet.data);
            has_audio = true;
        }
    }
    let after = std::fs::metadata(path).ok()?;
    (has_audio
        && before.len() == after.len()
        && before.modified().ok()? == after.modified().ok()?)
    .then(|| format!("{:x}", hash.finalize()))
}
