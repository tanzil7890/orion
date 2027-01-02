"""Issue disposable test identities. Never consume a host trust store or save the CA key."""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def generate(root: Path):
    """Create the node channel. The client is the trusted forwarding edge."""
    _pair(root, "node", "edge")


def generate_ingress(root: Path):
    """A separate CA and keys for the private, single-principal client channel."""
    _pair(root, "ingress", "client")


def _pair(root, server, caller):
    root = root.resolve()
    root.mkdir(mode=0o700, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        work = Path(tmp)

        def openssl(*args):
            subprocess.run(["openssl", *args], check=True, timeout=10, cwd=work,
                           umask=0o077, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)

        def private_key():
            openssl("ecparam", "-genkey", "-noout", "-name", "prime256v1", "-out", "key.pem")

        (work / "profile").write_text("""[req]
distinguished_name=dn
[dn]
[ca]
basicConstraints=critical,CA:TRUE,pathlen:0
keyUsage=critical,keyCertSign,cRLSign
subjectKeyIdentifier=hash
[node]
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature
extendedKeyUsage=serverAuth
subjectAltName=DNS:orion-node.internal
[edge]
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature
extendedKeyUsage=clientAuth
subjectAltName=DNS:orion-edge.internal
[ingress]
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature
extendedKeyUsage=serverAuth
subjectAltName=DNS:orion-edge.internal
[client]
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature
extendedKeyUsage=clientAuth
subjectAltName=DNS:uid-60977.orion.internal
""")
        private_key()
        (work / "key.pem").rename(work / "ca.key")
        openssl("req", "-new", "-x509", "-config", "profile", "-extensions", "ca",
                "-key", "ca.key", "-sha256", "-days", "1", "-subj", f"/CN=Orion private {server} test CA",
                "-out", "ca.pem")
        openssl("x509", "-in", "ca.pem", "-outform", "DER", "-out", "ca.der")
        for serial, role in enumerate((server, caller), 1):
            folder = root / role
            folder.mkdir(mode=0o700)
            private_key()
            openssl("req", "-new", "-key", "key.pem", "-config", "profile",
                    "-subj", f"/CN=orion-{role}.internal", "-out", "request.pem")
            openssl("x509", "-req", "-in", "request.pem", "-CA", "ca.pem", "-CAkey", "ca.key",
                    "-set_serial", str(serial), "-sha256", "-days", "1", "-extfile", "profile",
                    "-extensions", role, "-outform", "DER", "-out", folder / "cert.der")
            openssl("pkcs8", "-topk8", "-nocrypt", "-in", "key.pem", "-outform", "DER",
                    "-out", folder / "key.der")
            if role == "client":
                # Python's SSLContext accepts PEM for local identity material.
                openssl("x509", "-inform", "DER", "-in", folder / "cert.der",
                        "-out", folder / "cert.pem")
                openssl("pkcs8", "-topk8", "-nocrypt", "-in", "key.pem",
                        "-out", folder / "key.pem")
            shutil.copy(work / "ca.der", folder / "ca.der")
        for role, peer in ((server, caller), (caller, server)):
            shutil.copy(root / peer / "cert.der", root / role / "peer.der")


if __name__ == "__main__":
    root = Path(sys.argv[1])
    generate(root)
    if sys.argv[2:] == ["--ingress"]:
        generate_ingress(root)
