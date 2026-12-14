# Orca Whirlpool fixtures (Solana devnet)

What `tests/runtime_orca.rs` runs Broker's `slice_swap` against, and what the
agent's `orca` module is unit-tested on (`agent/src/orca.rs`). All of it was
read from devnet with read-only JSON-RPC; no key was involved.

| File | What | Size |
| --- | --- | --- |
| `whirlpool.so` | Orca's Whirlpool program `whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc` as deployed on devnet: its ProgramData account without the 45-byte header, as `solana program dump` writes it | 1,917,440 bytes |
| `program.json` | The ProgramData address, the slot the program was last deployed at, the RPC, and the SHA-256 of `whirlpool.so` | |
| `accounts/<address>.bin` | The raw data of each account Whirlpool's `swap` reads when devSAMO is sold in pool `EgxU92G34jw6QDG9RuTX9StFg1PmHuDqkRKAE5kVEiZ4` (devSAMO/devUSDC): the pool, both mints, both pool vaults and the three tick arrays, all read in one `getMultipleAccounts` call | 31,111 bytes in 8 files |
| `capture.json` | The slot and block time of that call, the RPC, and each account's role, owner, lamports, length and SHA-256. The oracle address `["oracle", pool]` is listed with `"exists": false`: it is not an account on devnet | |
| `slice.json` | Written by the test, not by hand: the pool as decoded, the virtual reserves measured from it, and the route, data and result of the slice the test sold | |

`whirlpool.so` is Orca's work, under the Orca License (non-commercial use; see
`LICENSE` in `orca-so/whirlpools`). It is used here only to test against, and
the public copy of this repository does not include it:
`python3 programs/broker/tests/fixtures/orca/capture.py fetch` downloads it
from devnet with read-only JSON-RPC and checks it against `program.json`. The
two workflows run that step before the proof.

Captured on 14 December 2026 from `https://api.devnet.solana.com`: the
accounts at slot 532,937,029 (block time 1,797,240,547), the program as
deployed at slot 439,560,432. `capture.json` and `program.json` are the
record; this paragraph is a copy.

The swap names eleven accounts (token program, token authority, pool, two
owner accounts, two pool vaults, three tick arrays, the oracle). It reads
neither the Whirlpools config nor the fee tier, so they are not captured.

## Refreshing

```sh
python3 programs/broker/tests/fixtures/orca/capture.py            # program and accounts
python3 programs/broker/tests/fixtures/orca/capture.py accounts   # the pool only
GENERATE_FIXTURES=1 cargo test -p broker --features runtime-tests --test runtime_orca
(cd agent && cargo test orca)
```

`ORCA_RPC` names another endpoint (`https://rpc.magicblock.app/devnet` when
the public one answers 429). The test's numbers are computed from the
captured state, so a new capture needs no edit to the test; `slice.json` must
be rewritten (the third line) because it records them, and then the agent's
tests read the new file.

Update the table and the paragraph above from the script's output.
