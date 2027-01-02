use orion_artifacts::{Descriptor, Digest, MediaType};
use orion_domain::{Capability, OrganizationId, ProjectId, Scope};
use orion_errors::Code;
use orion_image::{MAX_ENVELOPE, Manifest, fixture, sign, verify};
use ring::signature::{Ed25519KeyPair, KeyPair};

fn scope() -> Scope {
    Scope {
        org: OrganizationId::generate(),
        project: ProjectId::generate(),
    }
}

#[test]
fn canonical_revisions_require_exact_scope_trust_and_signed_metadata() {
    let project = scope();
    let (key, bytes) = fixture(project, "flash-v2", 1);
    let first = verify(&bytes, &key, project).unwrap();
    assert_eq!(fixture(project, "flash-v2", 1).1, bytes);
    let next = verify(&fixture(project, "flash-v2", 2).1, &key, project).unwrap();
    assert_eq!(first.image(), next.image());
    assert_ne!(first.revision(), next.revision());
    assert_eq!(first.scope(), project);
    assert_eq!(first.sequence(), 1);
    assert_eq!(first.name(), "flash-v2");
    for foreign in [
        Scope {
            org: scope().org,
            ..project
        },
        Scope {
            project: scope().project,
            ..project
        },
    ] {
        assert_eq!(verify(&bytes, &key, foreign).unwrap_err(), Code::Forbidden);
    }
    let changed = String::from_utf8(bytes.clone())
        .unwrap()
        .replace("flash-v2", "flash-v3");
    assert_eq!(
        verify(changed.as_bytes(), &key, project).unwrap_err(),
        Code::Forbidden
    );
    assert_eq!(
        verify(&bytes, &[0; 32], project).unwrap_err(),
        Code::Forbidden
    );
    assert_eq!(
        verify(&[0; MAX_ENVELOPE + 1], &key, project).unwrap_err(),
        Code::PayloadTooLarge
    );
    let text = String::from_utf8(bytes).unwrap();
    for altered in [
        format!("{text}\n"),
        text.replace("{\"manifest\"", "{\"extra\":0,\"manifest\""),
        text.replace("\"version\":1", "\"version\":1,\"version\":1"),
    ] {
        assert_eq!(
            verify(altered.as_bytes(), &key, project).unwrap_err(),
            Code::InvalidArgument
        );
    }
}

#[test]
fn policy_holds_even_for_credentials_with_a_valid_signature() {
    let project = scope();
    let (key, bytes) = fixture(project, "flash-v2", 1);
    let admitted = verify(&bytes, &key, project).unwrap();
    let issuer =
        Ed25519KeyPair::from_seed_unchecked(Digest::of(b"policy test").as_bytes()).unwrap();
    let edits: &[fn(&mut Manifest)] = &[
        |m| m.sequence = 0,
        |m| m.sequence = i32::MAX as u64 + 1,
        |m| m.name = "../private".into(),
        |m| m.profile.architecture = "aarch64".into(),
        |m| m.profile.backend = "light".into(),
        |m| m.profile.channel = "production".into(),
        |m| m.profile.maximum_capabilities.push(Capability::Filesystem),
        |m| m.profile.snapshot_kind = "sandbox_checkpoint".into(),
        |m| m.snapshot = Descriptor::of(&[1; 80], MediaType::Memory).unwrap(),
        |m| m.image.guest_lock = Digest::of(b"wrong lock"),
        |m| m.image.component = Descriptor::of(b"replaced", MediaType::Component).unwrap(),
        |m| m.evidence.sbom = Digest::of(b"unapproved graph"),
        |m| m.evidence.compatibility = m.evidence.sbom,
        |m| m.evidence.vulnerabilities = Digest::of(&[]),
        |m| m.version += 1,
    ];
    for edit in edits {
        let mut manifest = admitted.manifest().clone();
        edit(&mut manifest);
        assert!(sign(manifest.clone(), &issuer).is_err());
        // Construct a signed but policy-incompatible envelope independently.
        let raw = serde_json::to_vec(&manifest).unwrap();
        let signature =
            issuer.sign(&[b"orion.private.flash.template.v1\0".as_slice(), &raw].concat());
        let envelope = format!(
            "{{\"manifest\":{},\"signature\":\"{}\"}}",
            String::from_utf8(raw).unwrap(),
            hex::encode(signature.as_ref())
        );
        assert!(matches!(
            verify(
                envelope.as_bytes(),
                issuer.public_key().as_ref().try_into().unwrap(),
                project
            ),
            Err(Code::IncompatibleTemplate | Code::InvalidArgument)
        ));
    }
}

#[test]
fn component_and_warm_template_are_disjoint_from_encrypted_tenant_chunks() {
    for kind in [MediaType::Component, MediaType::WarmTemplate] {
        let d = Descriptor::of(&[1; 80], kind).unwrap();
        assert_eq!(d.payload_size(), 80);
        assert_ne!(d, Descriptor::of(&[1; 80], MediaType::Memory).unwrap());
        let json = serde_json::to_string(&d)
            .unwrap()
            .replace("none\"}", "aes256_gcm\"}");
        assert!(serde_json::from_str::<Descriptor>(&json).is_err());
    }
}
