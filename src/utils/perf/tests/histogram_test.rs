use super::*;

#[test]
fn bucket_index_maps_boundaries_monotonically() {
    assert_eq!(bucket_index_us(0), 0);
    assert_eq!(bucket_index_us(999), 0);
    assert_eq!(bucket_index_us(1_000), 1);
    assert_eq!(bucket_index_us(1_999), 1);
    assert_eq!(bucket_index_us(2_000), 2);
    assert_eq!(bucket_index_us(15_999), 5);
    assert_eq!(bucket_index_us(16_000), 6);
    assert_eq!(bucket_index_us(49_999), 8);
    assert_eq!(bucket_index_us(50_000), 9);
    assert_eq!(bucket_index_us(9_999_999), BUCKET_COUNT - 2);
    assert_eq!(bucket_index_us(10_000_000), BUCKET_COUNT - 1);
    assert_eq!(bucket_index_us(u64::MAX), BUCKET_COUNT - 1);
}

#[test]
fn atomic_histogram_records_drains_and_resets() {
    let hist = AtomicHistogram::new();
    hist.record_us(500); // bucket 0 (<1ms)
    hist.record_us(5_000); // bucket 3 (4..8ms)
    hist.record_us(5_500); // bucket 3 (4..8ms)
    hist.record_us(120_000); // bucket 11 (100..150ms)

    let first = hist.take();
    assert_eq!(first[0], 1);
    assert_eq!(first[3], 2);
    assert_eq!(first[11], 1);
    assert_eq!(first.iter().sum::<u64>(), 4);

    let second = hist.take();
    assert_eq!(second.iter().sum::<u64>(), 0);
}

#[test]
fn percentiles_merge_across_windows_and_respect_max_clamp() {
    let mut w1 = [0u64; BUCKET_COUNT];
    let mut w2 = [0u64; BUCKET_COUNT];
    // 90 fast samples (<1ms) in window 1, 9 medium samples (16..24ms) + 1 slow (300..500ms) in window 2.
    w1[0] = 90;
    w2[6] = 9;
    w2[14] = 1;

    let mut merged = [0u64; BUCKET_COUNT];
    merge_buckets(&mut merged, &w1);
    merge_buckets(&mut merged, &w2);

    let (p50, p95, p99) = percentiles_ms(&merged, Some(340.0)).expect("non-empty");
    assert!(p50 <= 1.0, "p50={p50}");
    assert!((16.0..=24.0).contains(&p95), "p95={p95}");
    assert!((16.0..=24.0).contains(&p99), "p99={p99}");

    // At p100 / overflow clamp: single 12000ms sample clamped to observed max.
    let mut overflow = [0u64; BUCKET_COUNT];
    overflow[BUCKET_COUNT - 1] = 1;
    let p99_over = percentile_ms(&overflow, 0.99, Some(12_345.0)).expect("overflow");
    assert!((p99_over - 12_345.0).abs() < 0.2, "p99_over={p99_over}");

    // Empty returns None.
    assert_eq!(percentiles_ms(&[0u64; BUCKET_COUNT], None), None);
}

#[test]
fn parse_buckets_validates_length_and_values() {
    let ok = serde_json::json!(vec![1u64; BUCKET_COUNT]);
    assert_eq!(parse_buckets(&ok), Some([1u64; BUCKET_COUNT]));
    assert_eq!(parse_buckets(&serde_json::json!([1, 2, 3])), None);
    assert_eq!(parse_buckets(&serde_json::json!("bad")), None);
    let mut b = [0u64; BUCKET_COUNT];
    b[8] = 3; // 32..50ms
    b[9] = 4; // 50..75ms
    b[15] = 2; // 500..750ms
    assert_eq!(count_at_or_above_ms(&b, 50), 6);
}
