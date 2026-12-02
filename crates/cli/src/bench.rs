use super::{Result, open};
use std::{hint::black_box, time::Instant};

fn percentile(sorted: &[u64], percent: usize) -> u64 {
    sorted[(sorted.len() * percent).div_ceil(100) - 1]
}

pub fn measure(path: &str, passes: u32) -> Result<()> {
    let t = Instant::now();
    let mut dec = open(path)?;
    let open_ns = t.elapsed().as_nanos();
    let h = dec.info();
    let samples = u64::from(passes) * u64::from(h.frames);
    if samples == 0 || samples > 16_000_000 {
        return Err("benchmark needs 1..16000000 samples".into());
    }
    let mut times = Vec::with_capacity(samples as usize);
    let mut late = 0u64;
    let mut first_ns = 0;
    let deadline = 1_000_000_000 * u64::from(h.fps_den) / u64::from(h.fps_num);
    for pass in 0..passes {
        // Re-open one-frame clips so each pass actually decodes that picture.
        if pass > 0 && h.frames == 1 {
            dec = open(path)?;
        }
        for i in 0..h.frames {
            let t = Instant::now();
            black_box(dec.decode(black_box(i))?.pixels);
            let ns = t.elapsed().as_nanos() as u64;
            if times.is_empty() {
                first_ns = ns;
            }
            times.push(ns);
            late += u64::from(ns > deadline);
        }
    }
    let memory = dec.memory_usage();
    times.sort_unstable();
    let sum_ns: u128 = times.iter().map(|&v| u128::from(v)).sum();
    let mut seeks = Vec::new();
    let mut seed = 5731u32;
    for _ in 0..128 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let n = ((u64::from(seed) * u64::from(h.frames)) >> 32) as u32;
        let t = Instant::now();
        black_box(dec.decode(black_box(n))?.pixels);
        seeks.push(t.elapsed().as_nanos() as u64);
    }
    seeks.sort_unstable();
    println!(
        concat!(
            "{{\"samples\":{},\"open_ns\":{},\"first_frame_ns\":{},",
            "\"p50_ns\":{},\"p95_ns\":{},\"p99_ns\":{},\"max_ns\":{},\"decode_sum_ns\":{},",
            "\"deadline_ns\":{},\"late_decodes\":{},\"seek_p95_ns\":{},",
            "\"surface_bytes\":{},\"key_index_bytes\":{},\"scratch_bytes\":{},",
            "\"reader_bytes\":65536,\"gpu_utilization_pct\":null}}"
        ),
        samples,
        open_ns,
        first_ns,
        percentile(&times, 50),
        percentile(&times, 95),
        percentile(&times, 99),
        times[times.len() - 1],
        sum_ns,
        deadline,
        late,
        percentile(&seeks, 95),
        memory.surface,
        memory.key_index,
        memory.block_scratch
    );
    Ok(())
}
