# 0001 · One Rust workspace

Accepted for development. A single workspace permits atomic contract changes
and one dependency lock. Keep domain types independent of transports and host
libraries. Introduce crates at real boundaries. Split builds only when owners
can enforce compatibility independently. Target Linux x86-64 for qualification
and support development without virtualization. The owner has not selected a
distribution license. Keep registry publication disabled.
