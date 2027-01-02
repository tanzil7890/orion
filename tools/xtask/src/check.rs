use super::run;
pub fn all() -> Result<(), String> {
    run("just", &["verify-generated"])?;
    run("python3", &["tools/ci/names.py"])?;
    run("python3", &["tools/ci/plan_check.py"])?;
    run("python3", &["tools/benchmark/test_flash.py"])?;
    run("python3", &["tools/test_mac.py"])?;
    run(
        "python3",
        &["-I", "tests/integration/image-build/test_hermetic.py"],
    )?;
    run(
        "python3",
        &["-I", "tests/integration/image-build/test_reports.py"],
    )?;
    run("python3", &["tools/test_postgres.py"])?;
    run(
        "python3",
        &["tests/conformance/runtime/flash/test_apple.py"],
    )?;
    run(
        "rustfmt",
        &[
            "--edition",
            "2024",
            "--config",
            "skip_children=true",
            "--check",
            "crates/orion-runtime-flash/apple/main.rs",
            "crates/orion-runtime-flash/qualification/local.rs",
        ],
    )?;
    run("cargo", &["fmt", "--all", "--", "--check"])?;
    run(
        "cargo",
        &[
            "clippy",
            "--locked",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ],
    )?;
    run(
        "cargo",
        &["test", "--locked", "--workspace", "--all-features"],
    )?;
    run("just", &["test-contract"])?;
    run("cargo", &["doc", "--workspace", "--locked", "--no-deps"])
}
