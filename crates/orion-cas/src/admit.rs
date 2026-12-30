use crate::{Cas, Pin, io};
use orion_artifacts::{Descriptor, copy_verified};
use orion_errors::{Code, Result};
use rustix::fs::{self, Mode, OFlags as F};
use std::{
    fs::{File, Permissions},
    io::Read,
    os::unix::fs::PermissionsExt,
};
use uuid::Uuid;

struct Stage<'a> {
    cache: &'a Cas,
    name: String,
    file: File,
    published: bool,
}

impl Drop for Stage<'_> {
    fn drop(&mut self) {
        // On an I/O error leave the still-private file for the next scrub.
        if !self.published
            && let Ok(_guard) = self.cache.transaction()
        {
            let _ = self.cache.remove(&self.name);
        }
    }
}

impl Cas {
    // Best-effort watermark. Other scopes and processes can allocate on the
    // same volume during a transfer. Recheck after the staged file is synced.
    fn check_free(&self, required: u64) -> Result<()> {
        let info = fs::fstatvfs(&self.dir).map_err(io)?;
        let free = info.f_bavail.saturating_mul(info.f_frsize);
        if free
            .checked_sub(self.limits.reserve_bytes)
            .is_none_or(|n| n < required)
        {
            return Err(Code::ResourceExhausted);
        }
        Ok(())
    }

    fn stage(&self, size: u64) -> Result<Stage<'_>> {
        let _guard = self.transaction()?;
        let usage = self.inventory()?.usage;
        let reserved = usage
            .staged_bytes
            .checked_add(size)
            .ok_or(Code::ResourceExhausted)?;
        self.check_free(reserved)?;
        if usage.staged_objects >= self.limits.max_objects || reserved > self.limits.max_bytes {
            return Err(Code::ResourceExhausted);
        }
        let name = format!(".stage-{size}-{}", Uuid::new_v4().simple());
        let file = File::from(
            fs::openat(
                &self.dir,
                name.as_str(),
                F::RDWR | F::CREATE | F::EXCL | F::CLOEXEC | F::NOFOLLOW,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(io)?,
        );
        file.try_lock().map_err(io)?;
        Ok(Stage {
            cache: self,
            name,
            file,
            published: false,
        })
    }

    pub(super) fn admit(&self, descriptor: &Descriptor, source: &mut dyn Read) -> Result<Pin> {
        let mut stage = self.stage(descriptor.size())?;
        // Never call an arbitrary reader under the partition lock.
        copy_verified(descriptor, source, &mut stage.file)?;
        stage
            .file
            .set_permissions(Permissions::from_mode(0o400))
            .map_err(io)?;
        stage.file.sync_all().map_err(io)?;

        // Drop order releases this guard before Stage::drop on all paths.
        let _guard = self.transaction()?;
        match self.pin(descriptor) {
            Err(Code::NotFound) => {}
            result => return result,
        }
        self.check_free(0)?;
        self.make_room(descriptor.size())?;
        self.rename(&stage.name, &descriptor.digest().to_string())?;
        stage.published = true;
        stage.file.unlock().map_err(io)?;
        self.pin(descriptor)
    }
}
