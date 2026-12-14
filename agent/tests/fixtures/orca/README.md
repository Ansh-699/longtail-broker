# Whirlpool ground truth for `agent/src/walk.rs`

`walk.json` is what Orca's Whirlpool program itself paid, not what a model of
it predicts: the ELF dumped from devnet
(`programs/broker/tests/fixtures/orca/whirlpool.so`) run in LiteSVM on the
devSAMO/devUSDC pool captured at slot 532,937,029, for a plain wallet's
exact-input swaps in both directions, each on a fresh copy of the state.
`ground_truth_harness.rs.txt` is the scratch test that produced it (14 Dec
2026); it is not compiled here because the agent does not depend on LiteSVM.

| File | What |
| --- | --- |
| `walk.json` | 10 sales of devSAMO (one refused by the program: it runs past the three tick arrays) and 6 of devUSDC, with the output, the tick and the liquidity the program left the pool at; and the tick-array edge case below |
| `G13PKFAk….bin`, `76ntKkVq….bin`, `HCawgRPF….bin` | The pool's tick arrays starting at -112,640, -107,008 and -101,376 (above the price), read from `https://api.devnet.solana.com` at slot 532,945,381, where the pool and the arrays captured with it were byte for byte unchanged. 9,988 bytes each |

## The tick-array edge when mint B is sold

Orca starts the three arrays one array up when the current tick is inside
the last tick spacing of its array: `shift = aToB ? 0 : tickSpacing`
(`legacy-sdk/whirlpool/src/utils/swap-utils.ts:59-80`) and, in the program,
`tick_current_index + tick_spacing >= start_base + ticks_in_array` gives
offsets `[1, 2, 3]` (`programs/whirlpool/src/util/sparse_swap.rs:204-221`;
both at commit `044d0828`, 9 Dec 2026). `orca::tick_array_starts` follows
that rule.

Run against the dumped program with the pool's price set to tick -112,650
(the last spacing of the array at -118,272 begins at -112,704):

- Orca's arrays `[-112640, -107008, -101376]`: the swap succeeds.
- The unshifted arrays `[-118272, -112640, -107008]`: it succeeds too, with
  the same output. This program version looks the arrays it needs up among
  the ones it is given, so the first is ignored and the swap is left with two
  arrays instead of three.
- One tick before that region (-112,705), the shifted arrays are refused
  (`InvalidTickArraySequence`): the rule is exactly "inside the last spacing".
