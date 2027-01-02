"""Create a tiny offline OCI layout from inert test data. No guest code."""
import argparse
import gzip
import hashlib
import io
import json
from pathlib import Path
import tarfile

PREFIX = "application/vnd.oci.image."


def generate(root, malicious):
    root.mkdir(mode=0o700)
    blobs = root / "blobs/sha256"
    blobs.mkdir(parents=True)

    def digest(data):
        return "sha256:" + hashlib.sha256(data).hexdigest()

    def encode(value):
        return json.dumps(value, sort_keys=True, separators=(",", ":")).encode()

    def add(kind, data):
        pin = digest(data)
        (blobs / pin[7:]).write_bytes(data)
        return {"mediaType": PREFIX + kind, "size": len(data), "digest": pin}

    tar = io.BytesIO()
    with tarfile.open(fileobj=tar, mode="w", format=tarfile.USTAR_FORMAT) as archive:
        entry = tarfile.TarInfo("../escape" if malicious else "etc/orion-release")
        data = b"Orion development fixture\n"
        entry.size = len(data)
        archive.addfile(entry, io.BytesIO(data))
    raw = tar.getvalue()
    layer = add("layer.v1.tar+gzip", gzip.compress(raw, mtime=0))
    platform = {"architecture": "amd64", "os": "linux"}
    config = add("config.v1+json", encode({
        **platform, "rootfs": {"type": "layers", "diff_ids": [digest(raw)]},
    }))
    image = add("manifest.v1+json", encode({
        "schemaVersion": 2, "mediaType": PREFIX + "manifest.v1+json",
        "config": config, "layers": [layer],
    }))
    image["platform"] = platform
    image["annotations"] = {"org.opencontainers.image.ref.name": "orion.test/example:v1"}
    (root / "oci-layout").write_bytes(encode({"imageLayoutVersion": "1.0.0"}))
    (root / "index.json").write_bytes(encode({"schemaVersion": 2, "manifests": [image]}))
    print(image["digest"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("layout", type=Path)
    parser.add_argument("--malicious", action="store_true")
    args = parser.parse_args()
    generate(args.layout, args.malicious)
