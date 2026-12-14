#!/usr/bin/env bash
# LOCAL TEST: one disposable validator, generated keys, test mints, a mock
# swap venue and prices set by the script. Does not read a configured wallet
# or accept an RPC URL.
#
#   bash scripts/validator-recovery.sh
#
# The Rust buyer is killed after its bid lands and started again before the
# reveal; the house buyer restarts through an overlapping auction; the Rust
# verifier (agent/tests/local_validator.rs) then checks every closed mandate
# and balance on the validator. About three minutes.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 077
port=19699
mkdir -p target
run=$(mktemp -d "$PWD/target/broker-recovery.XXXXXXXX")
rpc=http://127.0.0.1:$port
validator=""
cleanup() {
  if [[ $? != 0 ]]; then tail -n 15 "$run/validator.log" "$run/ledger/validator.log" 2>/dev/null || true; fi
  if [[ -n "$validator" ]]; then
    kill -TERM "$validator" 2>/dev/null || true
    wait "$validator" || true
  fi
  # Only this invocation's new keys, ledger and SQLite files.
  node -e 'require("node:fs").rmSync(process.argv[1], {recursive:true,force:true})' "$run"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
unset BROKER_LOCAL_CUSTODY_TESTS BROKER_PROGRAM_ID
node --input-type=module - "$port" <<'JS'
import {createServer} from "node:net";
import {once} from "node:events";
const rpc = Number(process.argv[2]);
for (const port of [rpc-2, rpc-1, rpc, rpc+1]) {
  const server = createServer().listen(port,"127.0.0.1");
  await once(server,"listening");
  server.close();
}
JS
for role in authority program swap; do
  solana-keygen new --no-bip39-passphrase --silent --outfile "$run/$role.json"
done
program=$(solana-keygen pubkey "$run/program.json")
swap=$(solana-keygen pubkey "$run/swap.json")
authority=$(solana-keygen pubkey "$run/authority.json")
BROKER_PROGRAM_ID="$program" cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint --sbf-out-dir "$run"
cargo build-sbf --manifest-path programs/broker/tests/mock_swap/Cargo.toml --sbf-out-dir "$run"
cargo build --locked --manifest-path agent/Cargo.toml --target-dir agent/target --bin broker-agent
solana-test-validator --ledger "$run/ledger" --quiet --bind-address 127.0.0.1 \
  --gossip-port "$((port-2))" --rpc-port "$port" --faucet-port "$((port-1))" --dynamic-port-range "$((port+2))-$((port+102))" \
  --mint "$authority" --upgradeable-program "$program" "$run/broker.so" "$run/authority.json" \
  --bpf-program "$swap" "$run/mock_swap.so" >"$run/validator.log" 2>&1 &
validator=$!
for _ in {1..100}; do
  if ! kill -0 "$validator" 2>/dev/null; then
    tail -40 "$run/validator.log"
    exit 1
  fi
  if curl --silent --fail --max-time 2 "$rpc/health" | grep -q '^ok$'; then break; fi
  sleep 1
done
curl --silent --fail --max-time 2 "$rpc/health" | grep -q '^ok$'
node scripts/devnet-e2e.mjs --program "$program" --swap "$swap" --keypair "$run/authority.json" \
  --l1 "$rpc" --restart-buyer "$PWD/agent/target/debug/broker-agent" --send
BROKER_E2E_RPC="$rpc" BROKER_PROGRAM_ID="$program" cargo test --locked --manifest-path agent/Cargo.toml \
  --target-dir agent/target --test local_validator -- --ignored
