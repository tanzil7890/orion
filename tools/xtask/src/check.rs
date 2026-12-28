use super::run;
pub fn all() -> Result<(), String> {
    run("python3", &["tools/ci/names.py"])?;
    run("cargo", &["fmt", "--all", "--", "--check"])?;
    run(
        "cargo",
        &[
            "clippy",
            "--locked",
            "--workspace",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
    )?;
    run("cargo", &["test", "--locked", "--workspace"])?;
    run("cargo", &["doc", "--workspace", "--locked", "--no-deps"])
}
