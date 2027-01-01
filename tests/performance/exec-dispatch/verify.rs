//! Measure only successful, offline token verification. Exclude key generation,
//! signing, clock lookup, directory lookup, transport, dispatch and execution.
use orion_crypto::route_token::{MAX_TTL_MS, Signer, Verifier};
use ring::{rand::SystemRandom, signature::Ed25519KeyPair};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[test]
#[ignore = "manual offline credential benchmark, run with --release"]
fn offline_route_verification() {
    const WARMUP: usize = 128;
    const SAMPLES: usize = 10_000;
    let route = super::binding();
    let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let signer = Signer::from_pkcs8(1, key.as_ref()).unwrap();
    let verifier = Verifier::new(1, signer.public()).unwrap();
    let issued = now_ms();
    let tokens: Vec<_> = (0..64)
        .map(|_| {
            signer
                .issue(&route, "uid-60977", issued, issued + MAX_TTL_MS)
                .unwrap()
        })
        .collect();
    let mut samples = Vec::with_capacity(SAMPLES);
    for i in 0..WARMUP + SAMPLES {
        let token = &tokens[i % tokens.len()];
        let now = now_ms();
        let start = Instant::now();
        let claims = verifier.verify(token, now).unwrap();
        let ns = start.elapsed().as_nanos();
        assert_eq!(claims.binding, route);
        assert_eq!(claims.subject, "uid-60977");
        if i >= WARMUP {
            samples.push(ns);
        }
    }
    samples.sort_unstable();
    let percentile = |p: usize| samples[(p * SAMPLES).div_ceil(100) - 1];
    println!(
        "offline_route_verify_ns n={SAMPLES} warmup={WARMUP} tokens={} min={} mean={} p50={} p95={} p99={} max={}",
        tokens.len(),
        samples[0],
        samples.iter().sum::<u128>() / SAMPLES as u128,
        percentile(50),
        percentile(95),
        percentile(99),
        samples[SAMPLES - 1]
    );
}
