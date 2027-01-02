//! Adversarial data-only OCI fixtures. Never execute or extract an archive.
use flate2::{Compression as Level, write::GzEncoder};
use orion_artifacts::Digest;
use orion_errors::Code;
use orion_image::oci::{Compression, inspect};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
};
use tar::Header;
use tempfile::TempDir;

const TAG: &str = "orion.test/example:v1";
const MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
const CONFIG: &str = "application/vnd.oci.image.config.v1+json";
const TAR: &str = "application/vnd.oci.image.layer.v1.tar";
const GZIP: &str = "application/vnd.oci.image.layer.v1.tar+gzip";

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Level::fast());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn entry(path: &[u8], kind: u8, content: &[u8]) -> Vec<u8> {
    let mut h = Header::new_ustar();
    h.set_size(content.len() as u64);
    h.set_mode(0o644);
    let fields = h.as_ustar_mut().unwrap();
    fields.name[..path.len()].copy_from_slice(path);
    fields.typeflag[0] = kind;
    h.set_cksum();
    let mut data = h.as_bytes().to_vec();
    data.extend_from_slice(content);
    data.resize(data.len().next_multiple_of(512), 0);
    data
}

fn tar(entries: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = entries.concat();
    bytes.extend([0; 1024]);
    bytes
}

fn sample(value: &[u8]) -> Vec<u8> {
    tar(&[
        entry(b"etc/", b'5', b""),
        entry(b"etc/example", b'0', value),
    ])
}

fn blob_path(root: &Path, digest: Digest) -> PathBuf {
    root.join("blobs/sha256").join(&digest.to_string()[7..])
}

fn add_blob(root: &Path, bytes: &[u8], media: &str) -> Value {
    let digest = Digest::of(bytes);
    fs::write(blob_path(root, digest), bytes).unwrap();
    json!({"mediaType":media,"size":bytes.len(),"digest":digest})
}

fn write_layout(
    root: &Path,
    layers: &[(&[u8], &[u8], &str)],
    patch: impl Fn(&mut Value, &mut Value, &mut Value),
) -> Digest {
    fs::create_dir_all(root.join("blobs/sha256")).unwrap();
    fs::write(
        root.join("oci-layout"),
        br#"{"imageLayoutVersion":"1.0.0"}"#,
    )
    .unwrap();
    let mut config = json!({
        "architecture":"amd64","os":"linux",
        "rootfs":{"type":"layers","diff_ids":layers.iter().map(|(_,raw,_)|Digest::of(raw)).collect::<Vec<_>>()},
        "config":{"Env":["NEVER_ECHO=fixture-data"]}
    });
    let mut manifest = json!({
        "schemaVersion":2,"mediaType":MANIFEST,
        "layers":layers.iter().map(|(wire,_,media)| add_blob(root,wire,media)).collect::<Vec<_>>()
    });
    let mut index = json!({"schemaVersion":2,"manifests":[{
        "mediaType":MANIFEST,
        "platform":{"architecture":"amd64","os":"linux"},
        "annotations":{"org.opencontainers.image.ref.name":TAG}
    }]});
    patch(&mut config, &mut manifest, &mut index);
    manifest["config"] = add_blob(root, &serde_json::to_vec(&config).unwrap(), CONFIG);
    let descriptor = add_blob(root, &serde_json::to_vec(&manifest).unwrap(), MANIFEST);
    index["manifests"][0]["digest"] = descriptor["digest"].clone();
    index["manifests"][0]["size"] = descriptor["size"].clone();
    fs::write(root.join("index.json"), serde_json::to_vec(&index).unwrap()).unwrap();
    serde_json::from_value(descriptor["digest"].clone()).unwrap()
}

fn install(root: &Path, raw: &[u8]) -> Digest {
    write_layout(root, &[(raw, raw, TAR)], |_, _, _| {})
}

#[test]
fn mixed_layers_validate_in_order_and_repin_without_mutating_earlier_inspection() {
    let root = TempDir::new().unwrap();
    let path = root.path();
    let first = sample(b"prior");
    let second = sample(b"replacement");
    let gz = gzip(&second);
    let digest = write_layout(
        path,
        &[(&first, &first, TAR), (&gz, &second, GZIP)],
        |_, _, _| {},
    );
    let image = inspect(path, TAG, "amd64").unwrap();
    assert_eq!(image.manifest, digest);
    assert_eq!(image.layers.len(), 2);
    assert_eq!(image.layers[0].compression, Compression::None);
    assert_eq!(image.layers[1].compression, Compression::Gzip);
    assert_eq!(image.layers[1].size, gz.len() as u64);
    assert_eq!(image.layers[1].expanded_size, second.len() as u64);
    assert_eq!(image.layers[1].entries, 2);
    assert_eq!(image.layers[1].diff_id, Digest::of(&second));
    let json = serde_json::to_string(&image).unwrap();
    assert!(!json.contains(TAG));
    assert!(!json.contains("NEVER_ECHO"));
    let new = install(path, &second);
    assert_ne!(digest, new);
    assert_eq!(inspect(path, TAG, "amd64").unwrap().manifest, new);
    for reference in [digest.to_string(), format!("orion.test/example@{digest}")] {
        assert_eq!(inspect(path, &reference, "amd64").unwrap(), image);
    }
}

#[test]
fn generated_layout_matches_the_isolated_cli_fixture() {
    let tmp = TempDir::new().unwrap();
    for bad in [false, true] {
        let root = tmp.path().join(if bad { "bad" } else { "clean" });
        let mut gen_cmd = Command::new("python3");
        gen_cmd
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tests/security/malicious-image/layout.py"
            ))
            .arg(&root);
        if bad {
            gen_cmd.arg("--malicious");
        }
        let result = gen_cmd.output().unwrap();
        assert!(result.status.success());
        let digest = String::from_utf8(result.stdout).unwrap();
        let image = inspect(&root, TAG, "amd64");
        if bad {
            assert_eq!(image, Err(Code::Forbidden));
        } else {
            assert_eq!(image.unwrap().manifest.to_string(), digest.trim());
        }
    }
    assert!(!tmp.path().join("escape").exists());
}

#[test]
fn rejects_wrong_platform_unsupported_media_and_wrong_diff_ids() {
    let root = TempDir::new().unwrap();
    let raw = sample(b"test");
    type Patch = fn(&mut Value, &mut Value, &mut Value);
    for patch in [
        (|c: &mut Value, _: &mut Value, _: &mut Value| c["architecture"] = json!("arm64")) as Patch,
        |c, _, _| c["os"] = json!("windows"),
        |c, _, _| c["variant"] = json!("v4"),
        |c, _, _| c["rootfs"]["type"] = json!("wrong"),
        |c, _, _| c["rootfs"]["diff_ids"] = json!([]),
        |c, _, _| c["rootfs"]["diff_ids"] = json!([Digest::of(b"wrong")]),
        |_, m, _| m["schemaVersion"] = json!(1),
        |_, m, _| m["layers"][0]["size"] = json!(1),
        |_, m, _| m["layers"][0]["mediaType"] = json!("application/octet-stream"),
        |_, m, _| m["layers"][0]["urls"] = json!(["https://example.invalid"]),
        |_, m, _| m["layers"][0]["data"] = json!("extra"),
        |_, m, _| m["mediaType"] = json!(TAR),
        |_, _, i| i["manifests"][0]["platform"]["architecture"] = json!("arm64"),
        |_, _, i| i["manifests"][0]["mediaType"] = json!(CONFIG),
        |_, _, i| i["schemaVersion"] = json!(1),
    ] {
        write_layout(root.path(), &[(&raw, &raw, TAR)], patch);
        assert!(inspect(root.path(), TAG, "amd64").is_err());
    }
}

#[test]
fn limits_layout_metadata_and_refuses_ambiguous_tags() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path();
    install(path, &sample(b"test"));
    assert_eq!(inspect(path, TAG, "arm64"), Err(Code::IncompatibleTemplate));
    for name in [
        "../tag",
        "sha256:abc",
        "http://server/foo:v1",
        "repo@sha1:bad",
        "",
        "@sha256:bad",
    ] {
        assert_eq!(inspect(path, name, "amd64"), Err(Code::InvalidArgument));
    }
    assert_eq!(inspect(path, "missing", "amd64"), Err(Code::NotFound));
    let target = path.join("index.json");
    let mut index: Value = serde_json::from_slice(&fs::read(&target).unwrap()).unwrap();
    let one = index["manifests"][0].clone();
    index["manifests"] = json!([one, one]);
    fs::write(&target, serde_json::to_vec(&index).unwrap()).unwrap();
    assert_eq!(inspect(path, TAG, "amd64"), Err(Code::Conflict));
    fs::write(&target, vec![0; 65537]).unwrap();
    assert_eq!(inspect(path, TAG, "amd64"), Err(Code::PayloadTooLarge));
}

#[test]
fn checks_every_blob_before_use_and_refuses_links() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path();
    let raw = sample(b"x");
    let manifest = install(path, &raw);
    let image = inspect(path, TAG, "amd64").unwrap();
    for pin in [manifest, image.config, image.layers[0].digest] {
        let blob = blob_path(path, pin);
        let data = fs::read(&blob).unwrap();
        let mut wrong = data.clone();
        wrong[0] ^= 1;
        fs::write(&blob, wrong).unwrap();
        assert_eq!(inspect(path, TAG, "amd64"), Err(Code::Forbidden));
        fs::write(&blob, data).unwrap();
        let external = path.join("elsewhere");
        fs::hard_link(&blob, &external).unwrap();
        assert_eq!(inspect(path, TAG, "amd64"), Err(Code::Forbidden));
        fs::remove_file(&blob).unwrap();
        symlink(&external, &blob).unwrap();
        assert_eq!(inspect(path, TAG, "amd64"), Err(Code::Forbidden));
        fs::remove_file(&blob).unwrap();
        fs::rename(&external, &blob).unwrap();
    }
    fs::rename(path.join("blobs"), path.join("external")).unwrap();
    symlink("external", path.join("blobs")).unwrap();
    assert_eq!(inspect(path, TAG, "amd64"), Err(Code::Forbidden));
}

#[test]
fn rejects_traversal_privileged_modes_and_unsupported_records() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    for path in [
        "../escape",
        "/etc/test",
        "a/./b",
        "a/../x",
        "a//b",
        "a/b/",
        "a\\b",
        "c:/foo",
        "a/.wh.root",
        "a\0b",
    ] {
        install(root, &tar(&[entry(path.as_bytes(), b'0', b"inert")]));
        assert!(inspect(root, TAG, "amd64").is_err(), "{path}");
    }
    for kind in b"123467xgKLSP" {
        install(root, &tar(&[entry(b"etc/foo", *kind, b"")]));
        assert!(inspect(root, TAG, "amd64").is_err());
    }
    let mut header = Header::new_ustar();
    header.set_size(0);
    header.set_mode(0o4755);
    header.set_path("bin/bad").unwrap();
    header.set_cksum();
    install(root, &tar(&[header.as_bytes().to_vec()]));
    assert_eq!(inspect(root, TAG, "amd64"), Err(Code::Forbidden));
}

#[test]
fn detects_collisions_within_and_across_layers() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path();
    let file = entry(b"bin", b'0', b"test");
    let child = entry(b"bin/file", b'0', b"data");
    for (a, b) in [(&child, &file), (&file, &child), (&file, &file)] {
        install(path, &tar(&[a.clone(), b.clone()]));
        assert_eq!(inspect(path, TAG, "amd64"), Err(Code::Conflict));
    }
    let a = tar(&[file]);
    let b = tar(&[child]);
    for (a, b) in [(&a, &b), (&b, &a)] {
        write_layout(path, &[(a, a, TAR), (b, b, TAR)], |_, _, _| {});
        assert_eq!(inspect(path, TAG, "amd64"), Err(Code::Conflict));
    }
}

#[test]
fn rejects_corrupt_headers_padding_missing_terminators_and_concatenated_archives() {
    let tmp = TempDir::new().unwrap();
    let raw = sample(b"x");
    for index in [0, 1025, raw.len() - 1] {
        let mut wrong = raw.clone();
        wrong[index] ^= 1;
        install(tmp.path(), &wrong);
        assert!(inspect(tmp.path(), TAG, "amd64").is_err());
    }
    for wrong in [
        &raw[..raw.len() - 512],
        &raw[..raw.len() - 1],
        &[raw.clone(), raw.clone()].concat(),
    ] {
        install(tmp.path(), wrong);
        assert!(inspect(tmp.path(), TAG, "amd64").is_err());
    }
}

#[test]
fn enforces_entry_limit_and_expansion_limit_before_diff_id_or_tar_processing() {
    let tmp = TempDir::new().unwrap();
    let data = vec![0; 1024 * 1024];
    let bomb = gzip(&data);
    write_layout(
        tmp.path(),
        &[(&bomb, b"deliberately wrong", GZIP)],
        |_, _, _| {},
    );
    assert_eq!(
        inspect(tmp.path(), TAG, "amd64"),
        Err(Code::PayloadTooLarge)
    );
    let entries = (0..4097)
        .map(|n| entry(n.to_string().as_bytes(), b'0', b""))
        .collect::<Vec<_>>();
    install(tmp.path(), &tar(&entries));
    assert_eq!(
        inspect(tmp.path(), TAG, "amd64"),
        Err(Code::ResourceExhausted)
    );
}

#[test]
fn rejects_broken_gzip_checksums_trailing_bytes_and_second_members() {
    let tmp = TempDir::new().unwrap();
    let raw = sample(b"test");
    let gz = gzip(&raw);
    let mut corrupt = gz.clone();
    let crc = corrupt.len() - 8;
    corrupt[crc] ^= 1;
    for wire in [
        corrupt,
        gz[..gz.len() - 1].to_vec(),
        [gz.as_slice(), b"suffix"].concat(),
        [gz.clone(), gzip(b"")].concat(),
    ] {
        write_layout(tmp.path(), &[(&wire, &raw, GZIP)], |_, _, _| {});
        assert!(inspect(tmp.path(), TAG, "amd64").is_err());
    }
}

#[test]
fn accepts_arm64_and_literal_registry_port_only_under_matching_platform() {
    let root = TempDir::new().unwrap();
    let raw = sample(b"arm");
    let name = "localhost:5000/catalog/base:stable";
    let pin = write_layout(root.path(), &[(&raw, &raw, TAR)], |config, _, index| {
        config["architecture"] = json!("arm64");
        config["variant"] = json!("v8");
        let desc = &mut index["manifests"][0];
        desc["platform"]["architecture"] = json!("arm64");
        desc["annotations"]["org.opencontainers.image.ref.name"] = json!(name);
    });
    let image = inspect(root.path(), name, "arm64").unwrap();
    assert_eq!(image.manifest, pin);
    assert_eq!(image.architecture, "arm64");
    assert_eq!(
        inspect(root.path(), name, "amd64"),
        Err(Code::IncompatibleTemplate)
    );
    for invalid in ["host:0/base:v1", "host:99999/base:v1", "host:80/a:2/x:v1"] {
        assert_eq!(
            inspect(root.path(), invalid, "arm64"),
            Err(Code::InvalidArgument)
        );
    }
}

#[test]
fn hidden_prefix_traversal_and_positional_layout_metadata_are_rejected() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path();
    let mut header = Header::new_ustar();
    header.set_size(0);
    header.set_mode(0o644);
    header.set_path("safe").unwrap();
    header.as_ustar_mut().unwrap().prefix[..2].copy_from_slice(b"..");
    header.set_cksum();
    install(path, &tar(&[header.as_bytes().to_vec()]));
    assert_eq!(inspect(path, TAG, "amd64"), Err(Code::Forbidden));
    install(path, &sample(b"test"));
    for invalid in [
        r#"["1.0.0"]"#,
        r#"{"imageLayoutVersion":"1.0.0","imageLayoutVersion":"1.0.0"}"#,
    ] {
        fs::write(path.join("oci-layout"), invalid).unwrap();
        assert_eq!(inspect(path, TAG, "amd64"), Err(Code::InvalidArgument));
    }
}
