//! Headless comparison of fresh and reused frames, plus a full history scan.
use auraterm_terminal_model::{Snapshot, TerminalModel};
use std::{hint::black_box, time::Instant};

const SAMPLES: usize = 24;

fn median_us(batch: usize, mut run: impl FnMut()) -> f64 {
    for _ in 0..batch {
        run();
    }
    let mut samples = [0; SAMPLES];
    for sample in &mut samples {
        let start = Instant::now();
        for _ in 0..batch {
            run();
        }
        *sample = start.elapsed().as_nanos();
    }
    samples.sort_unstable();
    let mid = SAMPLES / 2;
    (samples[mid - 1] + samples[mid]) as f64 / (2_000.0 * batch as f64)
}

fn main() {
    let mut model = TerminalModel::new(120, 40);
    for _ in 0..10_040 {
        model.feed("000000042 AuraTerm 中文 e\u{301} status=ok\r\n".as_bytes());
    }
    let mut frame = Snapshot::default();
    model.snapshot_into(&mut frame);
    assert_eq!(frame, model.snapshot());

    let fresh = median_us(32, || {
        black_box(model.snapshot());
    });
    let reused = median_us(32, || {
        model.snapshot_into(&mut frame);
        black_box(&frame);
    });
    let mut reverse = false;
    let miss = median_us(1, || {
        assert!(model
            .find(black_box("missing text"), None, reverse)
            .is_none());
        reverse = !reverse;
    });
    println!("120x40 history=10000 samples={SAMPLES} median_us_per_call");
    println!("snapshot={fresh:.2} snapshot_into={reused:.2} search_miss={miss:.2}");
}
