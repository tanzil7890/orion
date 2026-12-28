use crate::Failure;

pub const MAX_ECHO: usize = 128;
pub const VERSION: &str = "0.20.0";

/// This check may refuse a probe. Passing it cannot admit a workload.
pub fn check_platform(version: &str) -> Result<(), Failure> {
    if version != VERSION {
        return Err(Failure::Version);
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        use std::os::unix::fs::FileTypeExt;
        let device = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/kvm")
            .map_err(|_| Failure::Device)?;
        if device
            .metadata()
            .is_ok_and(|m| m.file_type().is_char_device())
        {
            return Ok(());
        }
    }
    Err(Failure::Device)
}

#[test]
fn refuse_version_before_checking_host() {
    for bad in ["", "latest", "0.20", "0.20.1", "0.20.0-dev"] {
        assert_eq!(check_platform(bad), Err(Failure::Version));
    }
}
