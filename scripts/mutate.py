#!/usr/bin/env python3
"""Mutation check of the program: break one rule at a time and require a test to fail.

Each mutant is one edit of `programs/broker/src`. It is built for SBF into
`target/deploy-mutant` and the already-built LiteSVM test binaries are run
against that `.so` (the tests themselves are not rebuilt, so their own
arithmetic stays the original). A mutant no test notices is a rule nobody
tests. The source is restored after every mutant.

    pnpm build:program && pnpm build:mock-swap
    python3 scripts/mutate.py            # every mutant
    python3 scripts/mutate.py slice      # only the ones whose name contains "slice"
"""
import json, os, shutil, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "programs/broker/src"
OUT = ROOT / "target/deploy-mutant"
FAST = ["runtime_auction", "runtime_mandate", "runtime_slice", "runtime_rollup"]
SLOW = ["runtime_property"]

# (name, file, original text (must occur exactly once), replacement)
MUTANTS = [
    ("slice: minimum price not enforced", "slice.rs", "if !meets_min(qty, out, m.min_px) {", "if false {"),
    ("slice: any amount may leave the vault", "slice.rs", "if taken != Some(qty) {", "if false {"),
    ("slice: no maximum size", "slice.rs", "if qty > m.max_slice_qty || qty > m.remaining() {", "if qty > m.remaining() {"),
    ("slice: more than what is left", "slice.rs", "if qty > m.max_slice_qty || qty > m.remaining() {", "if qty > m.max_slice_qty {"),
    ("slice: no gap between slices", "slice.rs", "if now.saturating_sub(m.last_slice_at) < i64::from(m.min_gap) {", "if false {"),
    ("slice: any swap program", "slice.rs", "if state.swap_program == [0; 32] || swap_program.address().to_bytes() != state.swap_program {", "if false {"),
    ("slice: a delegate may stay on the vaults", "slice.rs", "if !token::untouched(vault_t, mandate.address())?\n        || !token::untouched(vault_usdc, mandate.address())?\n    {", "if false {"),
    ("slice: any signer is the agent", "slice.rs", "if !agent.is_signer() || agent.address().to_bytes() != m.agent {", "if !agent.is_signer() {"),
    ("slice: after expiry", "slice.rs", "    if now >= m.expiry {\n        return Err(Error::MandateExpired.into());\n    }\n    if qty == 0 {", "    if qty == 0 {"),
    ("slice: while paused", "slice.rs", "    if state.pause != 0 {\n        return Err(Error::Paused.into());\n    }\n    let m = load_mandate_mut", "    let m = load_mandate_mut"),
    ("slice: other vaults than the mandate's", "slice.rs", "if vault_t.address().to_bytes() != m.vault_t || vault_usdc.address().to_bytes() != m.vault_usdc\n    {", "if false {"),
    ("clear: the reserve is ignored", "auction.rs", "best_bid(&b.entries, b.reserve_px)\n    };", "best_bid(&b.entries, 0)\n    };"),
    ("clear: a cancelled or expired mandate still sells", "auction.rs", "let ended = m.status == mandate_status::CANCELLED || now >= m.expiry;", "let ended = false;"),
    ("clear: before the deadline", "auction.rs", "if !ended && now < l.reveal_until {", "if false {"),
    ("clear: the winner may be filled beyond the block", "auction.rs", "l.clear_qty = entry.qty.min(l.block_qty);", "l.clear_qty = entry.qty;"),
    ("clear: the latest bid wins a tie", "auction.rs", "if best.is_none_or(|b| entry.px > entries[b].px) {", "if best.is_none_or(|b| entry.px >= entries[b].px) {"),
    ("bid: below the minimum price or quantity", "auction.rs", "        if px < l.min_px || qty < l.min_bid_qty {\n            return Err(Error::BelowMinimum.into());\n        }\n        Entry {", "        Entry {"),
    ("bid: after the deadline", "auction.rs", "if l.status != listing_status::OPEN || b.phase != 0 || b.reserve_px == 0 || now >= l.deadline {", "if l.status != listing_status::OPEN || b.phase != 0 || b.reserve_px == 0 {"),
    ("bid: before the auction opened", "auction.rs", "if l.status != listing_status::OPEN || b.phase != 0 || b.reserve_px == 0 || now >= l.deadline {", "if l.status != listing_status::OPEN || b.phase != 0 || now >= l.deadline {"),
    ("bid: twice by one bidder", "auction.rs", "if b.find(&key).is_some() {", "if false {"),
    ("bid: a sealed bid may lock too little", "auction.rs", "if locked < cost(l.min_bid_qty, l.min_px).ok_or(overflow)? {", "if false {"),
    ("bid: someone else's escrow", "auction.rs", "if b.listing != listing.address().to_bytes() || escrow.address().to_bytes() != b.escrow {\n        return Err(KitError::InvalidAccount.into());\n    }\n    let now = now()?;\n    if l.status != listing_status::OPEN || b.phase != 0 || b.reserve_px == 0", "if b.listing != listing.address().to_bytes() {\n        return Err(KitError::InvalidAccount.into());\n    }\n    let now = now()?;\n    if l.status != listing_status::OPEN || b.phase != 0 || b.reserve_px == 0"),
    ("cost: rounded down, against the seller", "auction.rs", "u64::try_from(product.div_ceil(u128::from(PX_SCALE))).ok()", "u64::try_from(product / u128::from(PX_SCALE)).ok()"),
    ("reveal: any opening matches", "auction.rs", "if entry.px != 0 || commitment(&listing_key, &bidder, px, qty, &salt) != entry.commitment {", "if entry.px != 0 {"),
    ("reveal: a bid may cost more than it locked", "auction.rs", "if cost(qty, px).is_none_or(|cost| cost > entry.locked) {", "if false {"),
    ("reveal: before the deadline", "auction.rs", "    if now < l.deadline {\n        return Err(Error::AuctionOpen.into());\n    }\n    let index = b.find(&bidder).ok_or(Error::BadReveal)?;", "    let index = b.find(&bidder).ok_or(Error::BadReveal)?;"),
    ("reveal: below the minimums", "auction.rs", "    if px < l.min_px || qty < l.min_bid_qty {\n        return Err(Error::BelowMinimum.into());\n    }\n    if cost(qty, px)", "    if cost(qty, px)"),
    ("settle: tokens to any account", "auction.rs", "                || *winner_t.address() != token::canonical(&l.winner, &m.mint)\n", ""),
    ("settle: change to any account", "auction.rs", "                || *winner_usdc.address() != token::canonical(&l.winner, &state.usdc_mint)\n", ""),
    ("settle: payment to any account", "auction.rs", "                || proceeds.address().to_bytes() != l.proceeds_account\n", ""),
    ("refund: the winner takes its lock back", "auction.rs", "    if bidder == b.winner {\n        return Err(Error::NothingToRefund.into());\n    }\n", ""),
    ("refund: paid to any account", "auction.rs", "    if escrow.address().to_bytes() != b.escrow\n        || *destination.address() != token::canonical(&bidder, &token::mint_of(escrow)?)\n    {", "    if escrow.address().to_bytes() != b.escrow {"),
    ("refund: before clearing", "auction.rs", "    if b.phase == 0 {\n        return Err(Error::NotCleared.into());\n    }\n    let index = b.find(&bidder).ok_or(Error::NothingToRefund)?;", "    let index = b.find(&bidder).ok_or(Error::NothingToRefund)?;"),
    ("open: a stale reference", "auction.rs", "if !slot.slot.is_fresh(now, REF_MAX_AGE) {", "if false {"),
    ("open: another token's reference", "auction.rs", "    if slot.mint != m.mint {\n        return Err(KitError::InvalidAccount.into());\n    }\n", ""),
    ("open: any signer is the agent", "auction.rs", "    if !agent.is_signer() || agent.address().to_bytes() != m.agent {\n        return Err(Error::Unauthorized.into());\n    }\n    let l = load_listing(listing, program_id, false)?;\n    let b = load_book_mut(book, program_id)?;\n    if l.mandate != mandate.address().to_bytes() || b.listing", "    if !agent.is_signer() {\n        return Err(Error::Unauthorized.into());\n    }\n    let l = load_listing(listing, program_id, false)?;\n    let b = load_book_mut(book, program_id)?;\n    if l.mandate != mandate.address().to_bytes() || b.listing"),
    ("close_book: with bids still in it", "auction.rs", "    if b.count != 0 {\n        return Err(Error::BookNotEmpty.into());\n    }\n", ""),
    ("close: anyone before expiry", "mandate.rs", "if caller.address().to_bytes() != m.owner && now()? < m.expiry {", "if false {"),
    ("close: with a block out", "mandate.rs", "    if m.live != 0 {\n        return Err(Error::ListingLive.into());\n    }\n", ""),
    ("close: paid to any account", "mandate.rs", "    if *owner_t.address() != token::canonical(&m.owner, &m.mint)\n        || *owner_usdc.address() != token::canonical(&m.owner, &usdc_mint)\n    {", "    if false {"),
    ("cancel: by anyone", "mandate.rs", "    if m.owner != owner.address().to_bytes() {\n        return Err(Error::Unauthorized.into());\n    }\n    match m.status {", "    match m.status {"),
    ("create: a minimum price of zero", "mandate.rs", "        || min_px == 0\n", ""),
    ("create: an expiry beyond thirty days", "mandate.rs", "        || expiry > now.saturating_add(MAX_MANDATE_SECONDS)\n", ""),
    ("create: USDC as the token", "mandate.rs", "if usdc_mint.address().to_bytes() != state.usdc_mint || mint_key == state.usdc_mint {", "if usdc_mint.address().to_bytes() != state.usdc_mint {"),
    ("list: a block larger than what is left", "listing.rs", "    if block_qty > m.remaining() {\n        return Err(Error::BlockTooLarge.into());\n    }\n", ""),
    ("list: any signer is the agent", "listing.rs", "    let m = load_mandate_mut(mandate, program_id)?;\n    if !agent.is_signer() || agent.address().to_bytes() != m.agent {\n        return Err(Error::Unauthorized.into());\n    }\n    match m.status {", "    let m = load_mandate_mut(mandate, program_id)?;\n    if !agent.is_signer() {\n        return Err(Error::Unauthorized.into());\n    }\n    match m.status {"),
    ("list: after expiry", "listing.rs", "    if now >= m.expiry {\n        return Err(Error::MandateExpired.into());\n    }\n    if block_qty == 0 {", "    if block_qty == 0 {"),
    ("list: an auction that outlives the mandate", "listing.rs", "        || reveal_until >= m.expiry\n", ""),
    ("list: a second block while one is out", "listing.rs", "        mandate_status::LISTED => return Err(Error::ListingLive.into()),\n", "        mandate_status::LISTED => {}\n"),
    ("withdraw: twice", "listing.rs", "    if l.withdrawn != 0 {\n        return Ok(());\n    }\n", ""),
    ("withdraw: an open listing", "listing.rs", "if !matches!(l.status, listing_status::SETTLED | listing_status::UNSOLD) {", "if false {"),
    ("withdraw: into other vaults", "listing.rs", "    if vault_t.address().to_bytes() != m.vault_t\n        || vault_usdc.address().to_bytes() != m.vault_usdc\n", "    if false\n"),
    ("post_ref: by anyone", "reference.rs", "    let state = load_config(config, program_id)?;\n    if !reporter.is_signer() || reporter.address().to_bytes() != state.reporter {\n        return Err(Error::Unauthorized.into());\n    }\n    let value = i64::try_from(mid_px)", "    load_config(config, program_id)?;\n    let value = i64::try_from(mid_px)"),
    ("post_ref: a slot switches token while fresh", "reference.rs", "if slot.mint != [0; 32] && slot.slot.is_fresh(now, REF_MAX_AGE) {", "if false {"),
    ("dump_out: the fee is not taken off", "reference.rs", "Some((gross * u128::from(10_000 - fee_bps) / 10_000) as u64)", "Some(gross as u64)"),
    ("set_config: by anyone", "config.rs", "    if !admin.is_signer() || admin.address().to_bytes() != state.admin {\n        return Err(Error::Unauthorized.into());\n    }\n    check_bids(mode, reveal_secs)?;\n    if new_admin", "    check_bids(mode, reveal_secs)?;\n    if new_admin"),
    ("token: a delegate on the account goes unnoticed", "token.rs", "Ok(data[32..64] == *authority.as_ref() && data[72..76] == [0; 4] && data[129..133] == [0; 4])", "Ok(data[32..64] == *authority.as_ref() && data[129..133] == [0; 4])"),
    ("token: a close authority goes unnoticed", "token.rs", "Ok(data[32..64] == *authority.as_ref() && data[72..76] == [0; 4] && data[129..133] == [0; 4])", "Ok(data[32..64] == *authority.as_ref() && data[72..76] == [0; 4])"),
    ("token: a new owner goes unnoticed", "token.rs", "Ok(data[32..64] == *authority.as_ref() && data[72..76] == [0; 4] && data[129..133] == [0; 4])", "Ok(data[72..76] == [0; 4] && data[129..133] == [0; 4])"),
]


def run(command, env=None, quiet=True):
    return subprocess.run(command, cwd=ROOT, env=env, capture_output=quiet, text=True)


def test_binaries():
    """The built test executables, by test name."""
    result = run(["cargo", "test", "-p", "broker", "--features", "runtime-tests", "--no-run", "--message-format=json"])
    if result.returncode != 0:
        sys.exit("the tests do not build:\n" + result.stderr[-2000:])
    found = {}
    for line in result.stdout.splitlines():
        try:
            message = json.loads(line)
        except ValueError:
            continue
        if message.get("reason") == "compiler-artifact" and message.get("executable") and message["target"]["name"] in FAST + SLOW:
            found[message["target"]["name"]] = message["executable"]
    missing = [name for name in FAST + SLOW if name not in found]
    if missing:
        sys.exit(f"no test binary for {missing}")
    return found


def killed_by(binaries, names, env):
    for name in names:
        if run([binaries[name]], env=env).returncode != 0:
            return name
    return None


def main():
    only = sys.argv[1] if len(sys.argv) > 1 else ""
    binaries = test_binaries()
    OUT.mkdir(parents=True, exist_ok=True)
    shutil.copy(ROOT / "target/deploy/mock_swap.so", OUT / "mock_swap.so")
    env = {**os.environ, "SBF_OUT_DIR": str(OUT)}
    env.pop("DLP_SO", None)

    survivors, broken = [], []
    chosen = [m for m in MUTANTS if only in m[0]]
    for index, (name, file, original, replacement) in enumerate(chosen, 1):
        path = SRC / file
        source = path.read_text()
        if source.count(original) != 1:
            broken.append(name)
            print(f"[{index}/{len(chosen)}] STALE     {name}: the original text occurs {source.count(original)} times")
            continue
        try:
            path.write_text(source.replace(original, replacement))
            build = run(["cargo", "build-sbf", "--manifest-path", "programs/broker/Cargo.toml", "--features", "bpf-entrypoint", "--sbf-out-dir", str(OUT)])
            if build.returncode != 0:
                broken.append(name)
                print(f"[{index}/{len(chosen)}] NO BUILD  {name}")
                continue
            by = killed_by(binaries, FAST, env) or killed_by(binaries, SLOW, env)
        finally:
            path.write_text(source)
        if by:
            print(f"[{index}/{len(chosen)}] killed    {name}  ({by})", flush=True)
        else:
            survivors.append(name)
            print(f"[{index}/{len(chosen)}] SURVIVED  {name}", flush=True)

    print(f"\n{len(chosen) - len(survivors) - len(broken)} killed, {len(survivors)} survived, {len(broken)} not applied, of {len(chosen)}")
    for name in survivors:
        print(f"  survived: {name}")
    for name in broken:
        print(f"  not applied: {name}")
    sys.exit(1 if survivors or broken else 0)


if __name__ == "__main__":
    main()
