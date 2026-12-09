//! Host decode tool: `decode_raw IN.mp3 OUT.raw` decodes every frame with `Decoder`, writes the
//! interleaved PCM as s16le to OUT.raw and prints one JSON stats line on stdout: `frames` (Ok),
//! `bad`, `samples` (per channel), `channels` and `rate` (of the first Ok frame), `crc_checked`
//! and `crc_bad` (Ok frames whose `crc_ok` is `Some(_)`, `Some(false)`).
use mp3nav_core::decoder::{DecodeError, Decoder};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, input, output] = &args[..] else {
        eprintln!("usage: decode_raw IN.mp3 OUT.raw");
        std::process::exit(2);
    };
    let data = std::fs::read(input).unwrap_or_else(|e| {
        eprintln!("{input}: {e}");
        std::process::exit(1);
    });
    let mut dec = Box::new(Decoder::new());
    let mut pcm = [0i16; 2 * 1152];
    let mut raw = Vec::with_capacity(data.len() * 12);
    let (mut frames, mut bad, mut samples, mut channels, mut rate) = (0u64, 0u64, 0u64, 0u8, 0u32);
    let (mut crc_checked, mut crc_bad) = (0u64, 0u64);
    let mut pos = 0;
    while pos < data.len() {
        let d = dec.decode_frame(&data[pos..], &mut pcm);
        match d.result {
            Ok((n, info)) => {
                if frames == 0 {
                    (channels, rate) = (info.channels, info.sample_rate);
                }
                frames += 1;
                samples += n as u64;
                crc_checked += info.crc_ok.is_some() as u64;
                crc_bad += (info.crc_ok == Some(false)) as u64;
                for s in &pcm[..n * info.channels as usize] {
                    raw.extend_from_slice(&s.to_le_bytes());
                }
            }
            Err(DecodeError::Truncated) => break,
            Err(_) => bad += 1,
        }
        pos += d.used;
    }
    std::fs::write(output, &raw).unwrap_or_else(|e| {
        eprintln!("{output}: {e}");
        std::process::exit(1);
    });
    println!(
        "{{\"frames\": {frames}, \"bad\": {bad}, \"samples\": {samples}, \"channels\": {channels}, \"rate\": {rate}, \"crc_checked\": {crc_checked}, \"crc_bad\": {crc_bad}}}"
    );
}
