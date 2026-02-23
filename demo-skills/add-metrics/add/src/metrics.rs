use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

static REQUEST_COUNT: AtomicU64 = AtomicU64::new(0);

pub fn init_metrics() {
    println!("[METRICS] Metrics system initialized");
}

pub fn increment_requests() -> u64 {
    REQUEST_COUNT.fetch_add(1, Ordering::Relaxed) + 1
}

pub fn time_operation<F: FnOnce() -> T, T>(name: &str, f: F) -> T {
    let start = Instant::now();
    let result = f();
    let elapsed = start.elapsed();
    println!("[METRICS] {} took {:?}", name, elapsed);
    result
}
