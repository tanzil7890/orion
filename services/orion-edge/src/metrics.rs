//! Fixed-size, low-cardinality histograms. No identities, credentials or guest data.
use serde::Serialize;
use std::{
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Instant,
};

const BOUNDS_US: [u64; 12] = [
    10,
    25,
    50,
    100,
    250,
    500,
    1000,
    2000,
    5000,
    10000,
    100000,
    u64::MAX,
];

#[derive(Default)]
pub struct Histogram([AtomicU64; BOUNDS_US.len()]);

impl Histogram {
    pub fn record(&self, start: Instant) {
        let micros = start.elapsed().as_nanos().div_ceil(1000) as u64;
        self.0[BOUNDS_US.partition_point(|&bound| bound < micros)].fetch_add(1, Relaxed);
    }

    fn buckets(&self) -> [u64; BOUNDS_US.len()] {
        self.0.each_ref().map(|n| n.load(Relaxed))
    }
}

#[derive(Default)]
pub struct Metrics {
    pub auth: Histogram,
    pub directory: Histogram,
    pub dispatch: Histogram,
    pub total: Histogram,
    pub misses: AtomicU64,
    pub connections: AtomicU64,
    pub reuses: AtomicU64,
}

#[derive(Serialize)]
pub struct Snapshot {
    pub upper_us: [u64; BOUNDS_US.len()],
    pub auth: [u64; BOUNDS_US.len()],
    pub directory: [u64; BOUNDS_US.len()],
    pub dispatch: [u64; BOUNDS_US.len()],
    pub total: [u64; BOUNDS_US.len()],
    pub misses: u64,
    pub connections: u64,
    pub reuses: u64,
}

impl Metrics {
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            upper_us: BOUNDS_US,
            auth: self.auth.buckets(),
            directory: self.directory.buckets(),
            dispatch: self.dispatch.buckets(),
            total: self.total.buckets(),
            misses: self.misses.load(Relaxed),
            connections: self.connections.load(Relaxed),
            reuses: self.reuses.load(Relaxed),
        }
    }
}
