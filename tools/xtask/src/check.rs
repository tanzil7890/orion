use super::run;
pub fn all() -> Result<(), String> {
    run("just", &["verify-generated"])?;
    run("python3", &["tools/ci/names.py"])?;
    run("python3", &["tools/ci/plan_check.py"])?;
    run("python3", &["tools/benchmark/test_flash.py"])?;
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
