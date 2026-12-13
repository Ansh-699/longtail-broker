#!/usr/bin/env bash
# One disposable validator. Does not read a configured wallet or accept an RPC URL.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 077
case "${1:-}" in
  "") port=19999 ;;
  --recovery) port=19699 ;;
  *) echo "Usage: bash scripts/browser-validator.sh [--recovery]" >&2; exit 2 ;;
esac
mkdir -p target
run=$(mktemp -d "$PWD/target/broker-browser.XXXXXXXX")
rpc=http://127.0.0.1:$port
validator=""
cleanup() {
  if [[ $? != 0 ]]; then tail -n 15 "$run/validator.log" "$run/ledger/validator.log" 2>/dev/null || true; fi
  if [[ -n "$validator" ]]; then
    kill -TERM "$validator" 2>/dev/null || true
    wait "$validator" || true
  fi
  # Only this invocation's new keys, ledger, SQLite log and copied app.
  node -e 'require("node:fs").rmSync(process.argv[1], {recursive:true,force:true})' "$run"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
unset BROKER_LOCAL_CUSTODY_TESTS BROKER_PROGRAM_ID
node --input-type=module - "$port" <<'JS'
import {createServer} from "node:net";
import {once} from "node:events";
const rpc = Number(process.argv[2]);
for (const port of [rpc-2, rpc-1, rpc, rpc+1, ...(rpc === 19999 ? [18790,18791,18792,18793] : [])]) {
  const server = createServer().listen(port,"127.0.0.1");
  await once(server,"listening");
  server.close();
}
JS
for role in authority program swap agent tokenMint usdcMint; do
  solana-keygen new --no-bip39-passphrase --silent --outfile "$run/$role.json"
done
program=$(solana-keygen pubkey "$run/program.json")
swap=$(solana-keygen pubkey "$run/swap.json")
authority=$(solana-keygen pubkey "$run/authority.json")
BROKER_PROGRAM_ID="$program" cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint --sbf-out-dir "$run"
cargo build-sbf --manifest-path programs/broker/tests/mock_swap/Cargo.toml --sbf-out-dir "$run"
cargo build --locked --manifest-path agent/Cargo.toml --target-dir agent/target --bin broker-agent
if [[ $port == 19999 ]]; then
  # Compile a separate production bundle before the validator starts. Copy
  # only public sources so Next cannot discover a developer's environment.
  mkdir "$run/web"
  cp -R web/{app,features,next.config.ts,tsconfig.json,next-env.d.ts,package.json} "$run/web/"
  ln -s "$PWD/web/node_modules" "$run/web/node_modules"
  ln -s "$PWD/clients" "$run/clients"
  ln -s "$PWD/worker" "$run/worker"
  (
    cd "$run/web"
    env -i PATH="$PATH" HOME="$HOME" NEXT_TELEMETRY_DISABLED=1 NODE_OPTIONS=--max-old-space-size=1100 \
      NEXT_PUBLIC_BROKER_PROGRAM_ID="$program" NEXT_PUBLIC_CLUSTER=localnet NEXT_PUBLIC_L1_RPC_URL="$rpc" \
      NEXT_PUBLIC_USDC_MINT="$(solana-keygen pubkey "$run/usdcMint.json")" NEXT_PUBLIC_PRIVY_APP_ID="" \
      NEXT_PUBLIC_AGENT_ADDRESS="$(solana-keygen pubkey "$run/agent.json")" NEXT_PUBLIC_WORKER_URL=http://127.0.0.1:18793 \
      node node_modules/next/dist/bin/next build --webpack
  )
fi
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
if [[ $port == 19699 ]]; then
  node scripts/devnet-e2e.mjs --program "$program" --swap "$swap" --keypair "$run/authority.json" \
    --l1 "$rpc" --restart-buyer "$PWD/agent/target/debug/broker-agent" --send
  BROKER_E2E_RPC="$rpc" BROKER_PROGRAM_ID="$program" cargo test --locked --manifest-path agent/Cargo.toml \
    --target-dir agent/target --test local_validator -- --ignored
  exit
fi
node scripts/agents-e2e.mjs --browser --program "$program" --swap "$swap" --authority "$run/authority.json" \
  --l1 "$rpc" --data-dir "$run" --agent-bin "$PWD/agent/target/debug/broker-agent"
