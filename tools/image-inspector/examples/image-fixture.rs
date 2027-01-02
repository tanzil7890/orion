//! Generate public test metadata in a new directory. Never enroll this
//! reproducible test key as a service identity.
use orion_domain::{OrganizationId, ProjectId, Scope};
use orion_image::{fixture, verify};
use std::{
    env,
    fs::{DirBuilder, File},
    io::{self, Write},
    os::unix::fs::DirBuilderExt,
    path::Path,
};

fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let (Some(output), None) = (args.next(), args.next()) else {
        return Err(io::Error::other("Usage\n  image-fixture NEW_DIR"));
    };
    let dir = Path::new(&output);
    let scope = Scope {
        org: OrganizationId::generate(),
        project: ProjectId::generate(),
    };
    let (public, envelope) = fixture(scope, "flash-v2", 1);
    let signed =
        verify(&envelope, &public, scope).map_err(|_| io::Error::other("Invalid image fixture"))?;
    DirBuilder::new().mode(0o700).create(dir)?;
    File::create_new(dir.join("public.hex"))?.write_all(hex::encode(public).as_bytes())?;
    File::create_new(dir.join("template.json"))?.write_all(&envelope)?;
    println!("{} {} {}", scope.org, scope.project, signed.revision());
    Ok(())
}
