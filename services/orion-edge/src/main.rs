#[cfg(all(feature = "dev-edge", not(debug_assertions)))]
compile_error!("Edge qualification is unavailable in production builds");

#[cfg(all(target_os = "linux", feature = "dev-edge"))]
fn main() {
    orion_edge::transport::exec::serve().expect("isolated Linux edge");
}

#[cfg(not(all(target_os = "linux", feature = "dev-edge")))]
fn main() {
    eprintln!("Orion Edge requires the isolated Linux development profile");
    std::process::exit(1);
}
