use super::limits::{INITIAL_LOG, streamed_fixture};
use super::*;
use std::time::Instant;

const RECORDS_PER_BATCH: usize = 256;
const TEXT_BYTES: usize = 1024;
const TAIL_ITEMS: usize = 64;
const PAGE_ITEMS: usize = 100;

fn measure_fixture(batches: usize) -> io::Result<Fixture> {
    let title = format!("{}…", "x".repeat(80));
    streamed_fixture(Some(&title), |stage| {
        stage.write_all(INITIAL_LOG)?;
        let text = "x".repeat(TEXT_BYTES);
        let mut sequence = 0u64;
        let mut line = Vec::new();
        for _ in 0..batches {
            line.clear();
            line.extend_from_slice(br#"{"kind":"source_batch","record":["#);
            for offset in 0..RECORDS_PER_BATCH {
                if offset > 0 {
                    line.push(b',');
                }
                sequence += 1;
                line.extend_from_slice(
                    format!(
                        r#"{{"session":"{GOLDEN}","sequence":{sequence},"run":"run-golden","item":{{"kind":"user_text","text":""#
                    )
                    .as_bytes(),
                );
                line.extend_from_slice(text.as_bytes());
                line.extend_from_slice(b"\"}}");
            }
            line.extend_from_slice(b"]}\n");
            stage.write_all(&line)?;
        }
        Ok(())
    })
}

#[test]
#[ignore = "manual Windows history measurement; run one process per NXA_BENCH_BATCHES value"]
fn measure_windows_history_reads() {
    let batches = match std::env::var("NXA_BENCH_BATCHES") {
        Err(std::env::VarError::NotPresent) => 4,
        value => value.unwrap().parse::<usize>().unwrap(),
    };
    assert!(batches >= 4, "NXA_BENCH_BATCHES must be at least 4");
    let fixture = measure_fixture(batches).expect("measurement fixture");
    let golden = golden_id();
    let log_bytes = fs::metadata(fixture.events_path(&golden))
        .expect("log metadata")
        .len();
    let last = (batches * RECORDS_PER_BATCH) as u64;
    let inspection = fixture.inspect(KEY_A);

    let start = Instant::now();
    let listed = inspection.list_page(None, 10).expect("metadata listing");
    let list = start.elapsed();
    assert_eq!(listed.sessions.len(), 1);
    assert!(
        inspection.body_reads().is_empty(),
        "normal listing read a session body"
    );

    let start = Instant::now();
    let cold_page = inspection
        .records(&golden, last - TAIL_ITEMS as u64, TAIL_ITEMS)
        .expect("cold tail page");
    let cold = start.elapsed();
    assert_eq!(
        cold_page["records"].as_array().expect("cold rows").len(),
        TAIL_ITEMS
    );
    let cold_reads = inspection.body_reads();
    assert!(
        !cold_reads.is_empty() && cold_reads.iter().any(|&(offset, _)| offset == 0),
        "cold fold did not read from the start: {cold_reads:?}"
    );
    let cold_bytes: u64 = cold_reads.iter().map(|&(_, count)| count as u64).sum();

    let start = Instant::now();
    for _ in 0..10 {
        let (window, omitted) = inspection
            .restore_window(&golden, TAIL_ITEMS, TAIL_ITEMS * (TEXT_BYTES + 256))
            .expect("warm restore window");
        assert_eq!(window.len(), TAIL_ITEMS);
        assert_eq!(omitted as u64, last - TAIL_ITEMS as u64);
    }
    let warm = start.elapsed() / 10;
    let warm_reads = inspection.body_reads();
    assert!(
        !warm_reads.is_empty() && warm_reads.iter().all(|&(offset, _)| offset > 0),
        "warm tail rescanned the prefix: {warm_reads:?}"
    );
    let warm_bytes: u64 = warm_reads.iter().map(|&(_, count)| count as u64).sum();
    assert!(warm_bytes < 10 * log_bytes, "warm tail rescanned full logs");
    let hits_after_warm = inspection.cache_hits();
    assert!(hits_after_warm >= 10);

    let start = Instant::now();
    for index in 1..=10u64 {
        let after = last - index * PAGE_ITEMS as u64;
        let page = inspection
            .records(&golden, after, PAGE_ITEMS)
            .expect("reverse page");
        let rows = page["records"].as_array().expect("reverse rows");
        assert_eq!(rows.len(), PAGE_ITEMS);
        assert_eq!(rows[0]["sequence"].as_u64(), Some(after + 1));
        assert_eq!(
            rows[rows.len() - 1]["sequence"].as_u64(),
            Some(last - (index - 1) * PAGE_ITEMS as u64)
        );
    }
    let reverse = start.elapsed() / 10;
    let reverse_reads = inspection.body_reads();
    assert!(
        !reverse_reads.is_empty() && reverse_reads.iter().all(|&(offset, _)| offset > 0),
        "reverse pages rescanned the prefix: {reverse_reads:?}"
    );
    let reverse_bytes: u64 = reverse_reads.iter().map(|&(_, count)| count as u64).sum();
    let hits_after_reverse = inspection.cache_hits();
    assert!(hits_after_reverse >= hits_after_warm + 10);
    assert!(
        reverse_bytes < 10 * log_bytes,
        "reverse pages rescanned full logs"
    );

    let peak = nxa_windows::memory::peak_working_set_bytes().expect("peak working set");
    println!(
        "batches={batches} bytes={log_bytes} list={list:?} cold={cold:?} warm={warm:?} \
         reverse={reverse:?} peak_working_set={peak} cold_reads={} cold_bytes={cold_bytes} \
         warm_reads={} warm_bytes={warm_bytes} reverse_reads={} reverse_bytes={reverse_bytes} \
         cache_hits={hits_after_reverse}",
        cold_reads.len(),
        warm_reads.len(),
        reverse_reads.len(),
    );
}
