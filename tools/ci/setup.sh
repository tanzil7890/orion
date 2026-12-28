#!/usr/bin/env bash
set -euo pipefail
# Linux x86-64 CI only. Executables stay inside the runner's temp directory.
work="$(mktemp -d)"
cd "$work"
mkdir bin
download() {
  curl --fail --silent --show-error --location --retry 3 "$1" -o tool
  echo "$2  tool" | sha256sum --check
}
download https://github.com/casey/just/releases/download/1.40.0/just-1.40.0-x86_64-unknown-linux-musl.tar.gz 181b91d0ceebe8a57723fb648ed2ce1a44d849438ce2e658339df4f8db5f1263
tar -xzf tool -C bin just
download https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.3/cargo-deny-0.22.3-x86_64-unknown-linux-musl.tar.gz f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c
tar -xzf tool -C bin --strip-components=1 --wildcards '*/cargo-deny'
download https://github.com/gitleaks/gitleaks/releases/download/v8.24.3/gitleaks_8.24.3_linux_x64.tar.gz 9991e0b2903da4c8f6122b5c3186448b927a5da4deef1fe45271c3793f4ee29c
tar -xzf tool -C bin gitleaks
download https://github.com/bufbuild/buf/releases/download/v1.50.0/buf-Linux-x86_64 154ea883ce098eac4fa106ff9ee4e4964bb97f809dd8ec9c34a432b466ce1494
install -m 755 tool bin/buf
echo "$work/bin" >> "$GITHUB_PATH"
