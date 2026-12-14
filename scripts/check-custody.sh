#!/usr/bin/env bash
# Offline LiteSVM check of the build policy at a non-placeholder public
# address: BROKER_PROGRAM_ID from the environment (program.yml passes the
# address it builds for), else a fixed one nobody holds a key for. Never
# loads a wallet or contacts a cluster. The opt-in binary stays in a scratch
# directory, separate from the normal deployment build.
set -euo pipefail
cd "$(dirname "$0")/.."
out="$(mktemp -d)"
trap 'rm -rf -- "$out"' EXIT
export BROKER_PROGRAM_ID="${BROKER_PROGRAM_ID:-11111111111111111111111111111112}"
unset BROKER_LOCAL_CUSTODY_TESTS
cargo build-sbf --manifest-path programs/broker/tests/mock_swap/Cargo.toml --sbf-out-dir "$out"
export SBF_OUT_DIR="$out"
check_custody_build() {
  cargo build-sbf --manifest-path programs/broker/Cargo.toml --features "bpf-entrypoint$1" --sbf-out-dir "$out"
  cargo test -p broker --features "runtime-tests$1" --test runtime_mandate
}
check_custody_build ""
check_custody_build ",per"
BROKER_LOCAL_CUSTODY_TESTS=1 check_custody_build ",per"
