//! Read-only measurements on a user-selected project, without an audio device.
use brotools_engine::{MediaPool, Result, Session};
use std::{hint::black_box, path::PathBuf, time::Instant};

fn main() -> Result<()> {
    let path = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("provide a native project")?,
    );
    let mut doc = Session::load(&path)?;
    let mut pool = MediaPool::default();
    doc.bind_media(&path)?;
    let tiles = |doc: &Session, pool: &mut MediaPool| -> Result<Vec<_>> {
        let mut held = vec![];
        for clip in doc.tracks.iter().flat_map(|t| &t.clips) {
            held.push(pool.peak_tile(&path, doc.sample_rate, clip, 8192)?);
        }
        Ok(held)
    };
    let start = Instant::now();
    black_box(doc.compile(&path, &mut pool)?);
    let _visible = tiles(&doc, &mut pool)?;
    println!(
        "{} tracks · fresh verified decode and peaks {:?}",
        doc.tracks.len(),
        start.elapsed()
    );
    let start = Instant::now();
    black_box(doc.compile(&path, &mut pool)?);
    let check = start.elapsed();
    let start = Instant::now();
    for c in doc.tracks.iter().flat_map(|t| &t.clips) {
        black_box(pool.peaks(&path, doc.sample_rate, c, 8192)?);
    }
    println!(
        "Disk revalidation {check:?} · peak recomputation {:?}",
        start.elapsed()
    );
    let mut timings = Vec::with_capacity(51);
    for _ in 0..51 {
        let start = Instant::now();
        let next = doc.clone();
        let mut next_pool = pool.clone();
        black_box(next.audition(&path, &mut next_pool)?);
        black_box(tiles(&next, &mut next_pool)?);
        timings.push(start.elapsed());
    }
    timings.sort_unstable();
    println!(
        "Cached plan and peak lookup · median {:?} · max {:?}",
        timings[25], timings[50]
    );
    Ok(())
}
