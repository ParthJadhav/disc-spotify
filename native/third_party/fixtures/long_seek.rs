use std::convert::TryInto;
use self::core::{checksum::Crc32, io::Monitor};

// Repeat one interior page of actual encoded Vorbis (not dummy packets).
// Retain the original headers/first audio page, then rebuild sequence, granule,
// EOS and CRC. This synthesizes long files without checking in megabytes.
pub fn long_track(seed: &[u8], seconds: u64) -> (Vec<u8>, u64) {
    let mut pages=Vec::new();let mut at=0;
    while at<seed.len() {
        let n=usize::from(seed[at+26]);
        let size=27+n+seed[at+27..at+27+n].iter().map(|&v|usize::from(v)).sum::<usize>();
        pages.push(&seed[at..at+size]);at+=size;
    }
    let granule=|page:&[u8]|u64::from_le_bytes(page[6..14].try_into().unwrap());
    let mut end=granule(pages[2]);
    let step=granule(pages[3])-end;
    assert!((4000..=5200).contains(&pages[3].len()));
    let mut bytes=pages[..3].concat();let mut sequence=3u32;
    // Avoid geometric growth and a second large allocation on a 128 MiB DISC.
    let repeats = (seconds * 44100).saturating_sub(end).div_ceil(step);
    bytes.reserve_exact(repeats as usize * pages[3].len());
    while end<seconds*44100 {
        let mut page=pages[3].to_vec();end+=step;
        assert_eq!(page[5],0); // No partial packet/continuation at the repeat boundary.
        page[5]=if end>=seconds*44100 {4} else {0};
        page[6..14].copy_from_slice(&end.to_le_bytes());
        page[18..22].copy_from_slice(&sequence.to_le_bytes());sequence+=1;
        page[22..26].fill(0);
        let mut crc=Crc32::new(0);crc.process_buf_bytes(&page);
        page[22..26].copy_from_slice(&crc.crc().to_le_bytes());bytes.extend(page);
    }
    (bytes,end)
}
