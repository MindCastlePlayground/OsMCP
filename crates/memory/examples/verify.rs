//! Release benchmark and bracketed EX2 comparison. Prints aggregate counters only.
#[cfg(windows)]
fn main() -> Result<(), String> {
    use osmcp_memory::{Snapshot, deep};
    use std::time::Instant;
    for _ in 0..3 {
        Snapshot::capture(false)?;
    }
    let mut times = Vec::new();
    let mut counts = Vec::new();
    for _ in 0..30 {
        let at = Instant::now();
        let s = Snapshot::capture(false)?;
        times.push(at.elapsed().as_micros());
        counts.push(s.rows.len());
    }
    times.sort_unstable();
    counts.sort_unstable();
    println!(
        "30 full frames | rows {}..{} | median {:.3} ms | p95 {:.3} ms",
        counts[0],
        counts[29],
        (times[14] + times[15]) as f64 / 2000.,
        times[28] as f64 / 1000.
    );
    let (mut total, mut unavailable, mut changed, mut stable, mut ws, mut pws, mut commit) =
        (0, 0, 0, 0, 0, 0, 0);
    let (mut zeros, mut zeros_unavailable) = (0, 0);
    for _ in 0..5 {
        let a = Snapshot::capture(true)?;
        let reference: Vec<_> = a
            .rows
            .iter()
            .map(|p| deep::verify(p.pid, p.created))
            .collect();
        let b = Snapshot::capture(true)?;
        for (p, v) in a.rows.iter().zip(reference) {
            total += 1;
            zeros += usize::from(p.unverified_zero());
            let Ok(v) = v else {
                unavailable += 1;
                zeros_unavailable += usize::from(p.unverified_zero());
                continue;
            };
            let Some(q) = b.by_key(p.key()) else {
                changed += 1;
                continue;
            };
            if p.private_ws_bytes != q.private_ws_bytes
                || p.ws_incl_shared_bytes != q.ws_incl_shared_bytes
                || p.private_commit_bytes != q.private_commit_bytes
            {
                changed += 1;
                continue;
            }
            stable += 1;
            pws += usize::from(v.private_working_set_bytes == p.private_ws_bytes);
            ws += usize::from(v.working_set_bytes == p.ws_incl_shared_bytes);
            commit += usize::from(v.private_commit_bytes == p.private_commit_bytes);
        }
    }
    println!(
        "5 rounds | rows {total} | unavailable {unavailable} | changed or gone {changed} | stable {stable} | EX2 matches: private WS {pws}, WS {ws}, private commit {commit} | zero flags {zeros}, unavailable {zeros_unavailable}"
    );
    if stable == 0 {
        return Err("No stable processes for comparison".into());
    }
    Ok(())
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Requires Windows");
}
