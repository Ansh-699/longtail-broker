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
    python3 scripts/mutate.py --per      # the private-rollup build's mutants, against its suites
"""
import json, os, shutil, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "programs/broker/src"
OUT = ROOT / "target/deploy-mutant"
FAST = ["runtime_auction", "runtime_mandate", "runtime_slice", "runtime_rollup"]
SLOW = ["runtime_property"]
PER_FAST = ["runtime_sealed", "runtime_espl", "runtime_auction", "runtime_mandate", "runtime_slice"]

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
    ("slice: the agent's signature reaches the route", "slice.rs", "            account.is_writable() && !is_mandate,\n            is_mandate,", "            account.is_writable() && !is_mandate,\n            is_mandate || account.is_signer(),"),
    ("slice: other vaults than the mandate's", "slice.rs", "if vault_t.address().to_bytes() != m.vault_t || vault_usdc.address().to_bytes() != m.vault_usdc\n    {", "if false {"),
    ("ref: a second board while the first exists", "reference.rs", "        if current.owned_by(program_id) {\n            return Err(KitError::AlreadyInitialized.into());\n        }\n", ""),
    ("ref: any account as the payer's board", "reference.rs", "        if *current.address() != Address::find_program_address(&[REF_SEED, &kept], program_id).0 {\n            return Err(KitError::InvalidAccount.into());\n        }\n", ""),
    ("ref: the payer forgets the board's nonce", "reference.rs", "    load_payer(payer, program_id)?.ref_nonce = nonce;", "    load_payer(payer, program_id)?;"),
    ("clear: the reserve is ignored", "auction.rs", "best_bid(entries, *reserve_px)\n    };", "best_bid(entries, 0)\n    };"),
    ("clear: a cancelled or expired mandate still sells", "auction.rs", "let ended = m.status == mandate_status::CANCELLED || now >= m.expiry;", "let ended = false;"),
    ("clear: before the deadline", "auction.rs", "if !ended && now < l.reveal_until {", "if false {"),
    ("clear: every clear is the crank's quiet one", "auction.rs", "let quiet = data.u8().is_ok_and(|flag| flag == QUIET);", "let quiet = true;"),
    ("clear: the quiet one is never quiet", "auction.rs", "let quiet = data.u8().is_ok_and(|flag| flag == QUIET);", "let quiet = false;"),
    ("clear: the winner may be filled beyond the block", "auction.rs", "l.clear_qty = entry.qty.min(l.block_qty);", "l.clear_qty = entry.qty;"),
    ("clear: the latest bid wins a tie", "auction.rs", "if best.is_none_or(|b| entry.px > entries[b].px) {", "if best.is_none_or(|b| entry.px >= entries[b].px) {"),
    ("bid: below the minimum price or quantity", "auction.rs", "        if px < l.min_px || qty < l.min_bid_qty {\n            return Err(Error::BelowMinimum.into());\n        }\n        let cost", "        let cost"),
    ("bid: a bid may cost more than the fixed lock", "auction.rs", "            lock if cost <= lock => lock,", "            lock => lock,"),
    ("list: a fixed lock below the smallest bid", "listing.rs", "        _ => bid_lock >= smallest,", "        _ => true,"),
    ("list: commit and reveal with a fixed lock", "listing.rs", "        (bid_mode::COMMIT_REVEAL, _) => false,", "        (bid_mode::COMMIT_REVEAL, _) => true,"),
    ("bid: after the deadline", "auction.rs", "if l.status != listing_status::OPEN || *phase != 0 || *reserve_px == 0 || now >= l.deadline {", "if l.status != listing_status::OPEN || *phase != 0 || *reserve_px == 0 {"),
    ("bid: before the auction opened", "auction.rs", "if l.status != listing_status::OPEN || *phase != 0 || *reserve_px == 0 || now >= l.deadline {", "if l.status != listing_status::OPEN || *phase != 0 || now >= l.deadline {"),
    ("bid: twice by one bidder", "auction.rs", "if find(entries, &key).is_some() {", "if false {"),
    ("bid: a sealed bid may lock too little", "auction.rs", "if locked < cost(l.min_bid_qty, l.min_px).ok_or(overflow)? {", "if false {"),
    ("bid: someone else's escrow", "auction.rs", "if b.listing != listing.address().to_bytes() || escrow.address().to_bytes() != b.escrow {\n        return Err(KitError::InvalidAccount.into());\n    }\n    // An unsealed book", "if b.listing != listing.address().to_bytes() {\n        return Err(KitError::InvalidAccount.into());\n    }\n    // An unsealed book"),
    ("cost: rounded down, against the seller", "auction.rs", "u64::try_from(product.div_ceil(u128::from(PX_SCALE))).ok()", "u64::try_from(product / u128::from(PX_SCALE)).ok()"),
    ("reveal: any opening matches", "auction.rs", "if entry.px != 0 || commitment(&listing_key, &bidder, px, qty, &salt) != entry.commitment {", "if entry.px != 0 {"),
    ("reveal: a bid may cost more than it locked", "auction.rs", "if cost(qty, px).is_none_or(|cost| cost > entry.locked) {", "if false {"),
    ("reveal: before the deadline", "auction.rs", "    if now < l.deadline {\n        return Err(Error::AuctionOpen.into());\n    }\n    let index = find(&b.entries, &bidder).ok_or(Error::BadReveal)?;", "    let index = find(&b.entries, &bidder).ok_or(Error::BadReveal)?;"),
    ("reveal: below the minimums", "auction.rs", "    if px < l.min_px || qty < l.min_bid_qty {\n        return Err(Error::BelowMinimum.into());\n    }\n    if cost(qty, px)", "    if cost(qty, px)"),
    ("settle: tokens to any account", "auction.rs", "                || *winner_t.address() != token::canonical(&l.winner, &m.mint)\n", ""),
    ("settle: change to any account", "auction.rs", "                || *winner_usdc.address() != token::canonical(&l.winner, &state.usdc_mint)\n", ""),
    ("settle: payment to any account", "auction.rs", "                || proceeds.address().to_bytes() != l.proceeds_account\n", ""),
    ("refund: the winner takes its lock back", "auction.rs", "    if bidder == winner {\n        return Err(Error::NothingToRefund.into());\n    }\n", ""),
    ("refund: paid to any account", "auction.rs", "    if escrow.address().to_bytes() != *escrow_key\n        || *destination.address() != token::canonical(&bidder, &token::mint_of(escrow)?)\n    {", "    if escrow.address().to_bytes() != *escrow_key {"),
    ("refund: before clearing", "auction.rs", "    if b.phase == 0 {\n        return Err(Error::NotCleared.into());\n    }\n    let (listing_key, bb, winner)", "    let (listing_key, bb, winner)"),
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
    ("withdraw: twice", "listing.rs", "    if l.withdrawn != 0 && !owed {\n        return Ok(());\n    }\n", ""),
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

# The `per` build's private path (`sealed.rs` and what calls it), against
# `runtime_sealed` first.
PER_MUTANTS = [
    ("bid: on an unsealed private book", "auction.rs", "    if l.needs_seal() && b.sealed == 0 {\n        return Err(Error::NotSealed.into());\n    }\n", ""),
    ("open: the book is not recorded as sealed", "auction.rs", "        b.sealed = 1;\n", ""),
    ("open: the bids are neither made nor sealed", "auction.rs", "        crate::sealed::open_auction(program_id, mandate, listing, book, payer, &nonce, l.reveal_until, reserve, rest)?;\n", "        let _ = (mandate, listing, payer, reserve, rest);\n"),
    ("open: any permission account", "sealed.rs", "    if *bids.address() != bids_address\n        || *permission.address() != acl::permission_pda_from_permissioned_account(bids.address())\n    {", "    if *bids.address() != bids_address {"),
    ("open: any account as the sealed bids", "sealed.rs", "    if *bids.address() != bids_address\n        || *permission", "    if false\n        || *permission"),
    ("open: the crank's seed without the nonce", "sealed.rs", "        crank::nonce_seed(listing_key, nonce),", "        listing_key,"),
    ("bids: the book's own entries once sealed", "state.rs", "    if sealed == 0 {\n        return Ok((entries, reserve_px));", "    if true {\n        return Ok((entries, reserve_px));"),
    ("open: a lone crank account is taken as none", "sealed.rs", "        [_] => return Err(ProgramError::NotEnoughAccountKeys),\n        [] => None,", "        _ => None,"),
    ("open: the crank fires a second early", "sealed.rs", "wait.saturating_add(1).saturating_mul(SLOTS_PER_SECOND)", "wait.saturating_mul(SLOTS_PER_SECOND)"),
    ("custody: any program as the ephemeral token program", "sealed.rs", "    if *program.address() != spl::ESPL_TOKEN_PROGRAM_ID {", "    if false {"),
    ("custody: any account holds the block", "sealed.rs", "        || *a.block_t.address() != token::canonical(&listing_side, &mint_key)\n", "\n"),
    ("custody: any account takes the escrow", "sealed.rs", "        || *a.escrow.address() != token::canonical(&book_side, &usdc_key)\n", "\n"),
    ("custody: any account is taken for a custodian", "sealed.rs", "        if *account.address() != expected {\n            return Err(KitError::InvalidAccount.into());\n        }\n        Ok(Self {", "        Ok(Self {"),
    ("refund: the book signs for a custodian's escrow", "auction.rs", "_ if token::authority_of(escrow)? == book.address().to_bytes() => None,", "_ if true => None,"),
    ("withdraw: any eata", "sealed.rs", "    if *eata.address() != spl::EphemeralAta::find_pda(custodian.account.address(), mint.address()).0 {\n        return Err(KitError::InvalidAccount.into());\n    }\n", ""),
    ("withdraw: an eata of any program", "sealed.rs", "    if !eata.owned_by(&spl::ESPL_TOKEN_PROGRAM_ID) || eata.data_len() != spl::EphemeralAta::LEN {", "    if eata.data_len() != spl::EphemeralAta::LEN {"),
    ("withdraw: an eata of any size", "sealed.rs", "    if !eata.owned_by(&spl::ESPL_TOKEN_PROGRAM_ID) || eata.data_len() != spl::EphemeralAta::LEN {", "    if !eata.owned_by(&spl::ESPL_TOKEN_PROGRAM_ID) {"),
    ("withdraw: an empty eata is withdrawn too", "sealed.rs", "    if amount > 0 {\n        spl::WithdrawSplTokens", "    if true {\n        spl::WithdrawSplTokens"),
    ("withdraw: the caller's mints pick the eata", "sealed.rs", "    if token::mint_of(account)? != mint.address().to_bytes() {\n        return Err(KitError::InvalidAccount.into());\n    }\n", ""),
    ("list: a private listing without a fixed lock", "listing.rs", "        (_, 0) => kind != custody_kind::EPHEMERAL,", "        (_, 0) => true,"),
    ("list: a private listing with commit and reveal", "listing.rs", "        (bid_mode::COMMIT_REVEAL, 0) => kind != custody_kind::EPHEMERAL,", "        (bid_mode::COMMIT_REVEAL, 0) => true,"),
    ("settle: the retry sends the eatas again", "auction.rs", "&[(block_t, &mint, first), (proceeds, &usdc, first)]", "&[(block_t, &mint, true), (proceeds, &usdc, true)]"),
    ("settle: the first settle leaves the eatas", "auction.rs", "&[(block_t, &mint, first), (proceeds, &usdc, first)]", "&[(block_t, &mint, false), (proceeds, &usdc, false)]"),
    ("release: what it only checks is undelegated too", "sealed.rs", "        if !send {\n            continue;\n        }\n", ""),
    ("release: a listing not settled yet", "sealed.rs", "    if l.status != listing_status::SETTLED {\n        return Err(crate::Error::NotCleared.into());\n    }\n    let custodian", "    let custodian"),
    ("release: any mask", "sealed.rs", "    if l.custody != custody_kind::EPHEMERAL || !(1..=3).contains(&mask) {", "    if l.custody != custody_kind::EPHEMERAL {"),
    ("release: the escrow of a book not released", "sealed.rs", "    if b.released == 0 {\n        return Err(crate::Error::NotCleared.into());\n    }\n", ""),
    ("close_book: no retry form", "auction.rs", "    if b.delegated != 0 && (b.released == 0 || retry) {", "    if b.delegated != 0 && b.released == 0 {"),
    ("close_book: the retry at once", "auction.rs", "        if !first && now.saturating_sub(b.released_at) < COMMIT_RETRY_SECONDS {", "        if false {"),
    ("close_book: the retry sends the escrow again", "auction.rs", "&[(escrow, &usdc, first)]", "&[(escrow, &usdc, true)]"),
    ("custody: the custodians at their old guessable address", "sealed.rs", "    Address::find_program_address(&[CUSTODY_SEED, of.as_ref(), nonce], program_id)", "    Address::find_program_address(&[CUSTODY_SEED, of.as_ref()], program_id)"),
    ("list: the listing forgets its custody nonce", "listing.rs", "    l.custody_nonce = custody_nonce;\n", ""),
    ("list: the book forgets its custody nonce", "listing.rs", "    b.custody_nonce = custody_nonce;\n", ""),
    ("custody: any eata is opened for a custodian", "sealed.rs", "        check_eata(eata, user.address(), mint.address())?;\n", ""),
    ("delegate: the deposit comes from any vault", "sealed.rs", "    if vault_t.address().to_bytes() != deposit.vault_t || mint.address().to_bytes() != deposit.mint {", "    if false {"),
    ("withdraw: a stranger's eata holds up a listing that never left", "sealed.rs", "        if !delegated {\n            return Ok(());\n        }", "        if false {\n            return Ok(());\n        }"),
    ("withdraw: any eata is passed over", "sealed.rs", "        if !delegated {\n            return Ok(());\n        }", "        if true {\n            return Ok(());\n        }"),
    ("delegate: any eata is delegated", "sealed.rs", "        check_eata(eata, owner, mint)?;\n        spl::DelegateEphemeralAta {", "        spl::DelegateEphemeralAta {"),
    ("release: any token account is undelegated", "sealed.rs", "        if *account.address() != token::canonical(&owner_key, &mint.to_bytes()) {\n            return Err(KitError::InvalidAccount.into());\n        }\n", ""),
    ("settle: the winner is paid in the rollup", "auction.rs", "            if l.custody == custody_kind::EPHEMERAL {\n                // The winner is paid on mainnet", "            if false {\n                // The winner is paid on mainnet"),
    ("withdraw: the winner's tokens to any account", "listing.rs", "        if *winner_t.address() != token::canonical(&l.winner, &m.mint)\n            ||", "        if false\n            ||"),
    ("withdraw: the winner's change to any account", "listing.rs", "            || *winner_usdc.address() != token::canonical(&l.winner, &token::mint_of(proceeds)?)\n", "\n"),
    ("withdraw: the vault keeps the winner's change", "listing.rs", "(l.clear_qty, lock.saturating_sub(l.proceeds))", "(l.clear_qty, 0)"),
    ("withdraw: the sale counted again", "listing.rs", "    let first = l.withdrawn == 0;", "    let first = true;"),
    ("withdraw: the winner is paid again", "listing.rs", "        l.delivered = 1;\n    }\n    token::close(block_t", "    }\n    token::close(block_t"),
    ("withdraw: an account that is not open is paid", "listing.rs", "        if !token::is_open(winner_t) || !token::is_open(winner_usdc) {", "        if false {"),
    ("withdraw: the custodian's emptied eatas stay open", "sealed.rs", "    spl::CloseEphemeralAta {\n        owner: custodian.account,\n        eata,\n        recipient,\n    }\n    .invoke_signed(&[Signer::from(&seeds)])\n}", "    let _ = (eata, recipient, &seeds);\n    Ok(())\n}"),
    ("withdraw: an eata that is there is taken for closed", "sealed.rs", "    if eata.lamports() == 0 {", "    if true {"),
    ("withdraw: a later call reads the eatas again", "sealed.rs", "    if first {\n        empty_eata(", "    if true {\n        empty_eata("),
    ("withdraw: the eatas' rent to anyone", "listing.rs", "        || agent.address().to_bytes() != m.agent\n    {\n        return Err(KitError::InvalidAccount.into());\n    }\n    let first", "    {\n        return Err(KitError::InvalidAccount.into());\n    }\n    let first"),
    ("close_book: the escrow's eata stays, with what a stranger sent", "auction.rs", "            crate::sealed::exit_escrow(&keeper, escrow, token_program, agent, b.delegated != 0, rest)?;\n", ""),
    ("release: any eata is undelegated", "sealed.rs", "        check_eata(eata, owner.account.address(), mint)?;\n        if !send {", "        if !send {"),
]


def run(command, env=None, quiet=True):
    return subprocess.run(command, cwd=ROOT, env=env, capture_output=quiet, text=True)


def test_binaries(features, names):
    """The built test executables, by test name."""
    result = run(["cargo", "test", "-p", "broker", "--features", features, "--no-run", "--message-format=json"])
    if result.returncode != 0:
        sys.exit("the tests do not build:\n" + result.stderr[-2000:])
    found = {}
    for line in result.stdout.splitlines():
        try:
            message = json.loads(line)
        except ValueError:
            continue
        if message.get("reason") == "compiler-artifact" and message.get("executable") and message["target"]["name"] in names:
            found[message["target"]["name"]] = message["executable"]
    missing = [name for name in names if name not in found]
    if missing:
        sys.exit(f"no test binary for {missing}")
    return found


def killed_by(binaries, names, env):
    for name in names:
        if run([binaries[name]], env=env).returncode != 0:
            return name
    return None


def main():
    per = "--per" in sys.argv
    args = [arg for arg in sys.argv[1:] if arg != "--per"]
    only = args[0] if args else ""
    fast, slow = (PER_FAST, []) if per else (FAST, SLOW)
    binaries = test_binaries("runtime-tests,per" if per else "runtime-tests", fast + slow)
    program_features = "bpf-entrypoint,per" if per else "bpf-entrypoint"
    OUT.mkdir(parents=True, exist_ok=True)
    shutil.copy(ROOT / "target/deploy/mock_swap.so", OUT / "mock_swap.so")
    env = {**os.environ, "SBF_OUT_DIR": str(OUT)}
    env.pop("DLP_SO", None)

    survivors, broken = [], []
    chosen = [m for m in (PER_MUTANTS if per else MUTANTS) if only in m[0]]
    for index, (name, file, original, replacement) in enumerate(chosen, 1):
        path = SRC / file
        source = path.read_text()
        if source.count(original) != 1:
            broken.append(name)
            print(f"[{index}/{len(chosen)}] STALE     {name}: the original text occurs {source.count(original)} times")
            continue
        try:
            path.write_text(source.replace(original, replacement))
            build = run(["cargo", "build-sbf", "--manifest-path", "programs/broker/Cargo.toml", "--features", program_features, "--sbf-out-dir", str(OUT)])
            if build.returncode != 0:
                broken.append(name)
                print(f"[{index}/{len(chosen)}] NO BUILD  {name}")
                continue
            by = killed_by(binaries, fast, env) or killed_by(binaries, slow, env)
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
