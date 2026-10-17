//! Qualification-only harness; copied into a temporary workspace by the runner.
use librespot_playback::decoder::{AudioDecoder, SymphoniaDecoder};
use std::{fs::File, io::{BufWriter, Write}};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    let mut decoder = SymphoniaDecoder::new_strict(File::open(&args[1])?)?;
    decoder.bind_play_request(1, 0)?;
    let mut out = BufWriter::new(File::create(&args[2])?);
    let mut samples = 0_u64;
    while let Some((_, packet)) = decoder.next_packet()? {
        for &sample in packet.samples()? {
            assert!(sample.is_finite());
            out.write_all(&sample.to_le_bytes())?;
            samples += 1;
        }
    }
    out.flush()?;
    assert!(samples > 0);
    assert!(decoder.structural_evidence().unwrap().complete_for(1));
    println!("samples={samples} f64le strict_complete=true");
    Ok(())
}
