//! Hot gateway dispatch to a no-op backend, measured independently of the
//! node, guest, database, signing, request construction and transport.
#[path = "../../integration/edge-node/fixture.rs"]
mod fixture;
mod verify;

use fixture::*;
use orion_edge::{
    Batch, Binding, Request,
    metrics::Metrics,
    proxy::{Backend, Gateway},
};
use orion_errors::Result;
use std::time::Instant;

struct Noop;

impl Backend for Noop {
    fn lookup(&self, _: &Binding, _: &Metrics) -> Result<String> {
        panic!("hot dispatch unexpectedly needed a lookup")
    }

    fn forward(&self, _: &Binding, request: Request, _: &Metrics) -> Result<Batch> {
        Ok(Batch {
            version: 1,
            exec_id: request.frame.exec_id,
            next_sequence: 2,
            frames: vec![],
        })
    }
}

#[test]
#[ignore = "manual hot gateway benchmark, run with --release"]
fn hot_gateway_dispatch() -> Result<()> {
    const ROUNDS: usize = 100;
    const PER_ROUND: usize = 50;
    let route = binding();
    let issuer = signer();
    let mut samples = Vec::with_capacity(ROUNDS * PER_ROUND);
    for _ in 0..ROUNDS {
        // One warm-up then 50 distinct starts per replica. Keep the real
        // limiter enabled and stay below the per-sandbox burst budget.
        let edge = Gateway::new(keys(&issuer), route.region.clone(), Noop)?;
        edge.apply(update(&issuer, &route, false))?;
        let credential = token(&issuer, &route);
        edge.handle(SUBJECT, start(&credential, 64))?;
        for _ in 0..PER_ROUND {
            let request = start(&credential, 64);
            let id = request.frame.exec_id;
            let begin = Instant::now();
            let batch = edge.handle(SUBJECT, request)?;
            samples.push(begin.elapsed().as_nanos());
            assert_eq!(batch.exec_id, id);
        }
        let stats = edge.metrics.snapshot();
        assert_eq!(stats.misses, 0);
        assert_eq!(stats.dispatch.iter().sum::<u64>(), PER_ROUND as u64 + 1);
    }
    samples.sort_unstable();
    let n = samples.len();
    let percentile = |p: usize| samples[(p * n).div_ceil(100) - 1];
    println!(
        "hot_gateway_noop_ns n={n} replicas={ROUNDS} warmup={ROUNDS} min={} mean={} p50={} p95={} p99={} max={}",
        samples[0],
        samples.iter().sum::<u128>() / n as u128,
        percentile(50),
        percentile(95),
        percentile(99),
        samples[n - 1]
    );
    Ok(())
}
