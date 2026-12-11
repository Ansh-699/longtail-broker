//! The reference board: per token, the mid price, the pool reserves and the
//! fee the reporter read from the outside data source, and the dump price
//! computed from them.
//!
//! Reference values live only here. In rollup mode the board is an
//! ephemeral account, which cannot be committed, so none of it reaches
//! mainnet. The one value derived from it that is stored elsewhere, the
//! book's reserve price, is zeroed before the book is committed.

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};
use rollup_kit::{
    account::{bytes_mut, create_pda, init_header, now, Layout},
    magicblock,
    reference::Slot,
    seeds, Error as KitError, Reader,
};

use crate::{error::Error, state::*};

/// USDC atoms a constant-product pool holding `r_token` and `r_usdc` pays
/// for `q` token atoms after its fee: `r_usdc*q/(r_token+q) *
/// (10000-fee_bps)/10000`, each division rounded down.
pub fn dump_out(q: u64, r_token: u64, r_usdc: u64, fee_bps: u16) -> Option<u64> {
    if q == 0 || r_token == 0 || fee_bps > 10_000 {
        return None;
    }
    let (q, r_token, r_usdc) = (u128::from(q), u128::from(r_token), u128::from(r_usdc));
    let gross = r_usdc * q / (r_token + q);
    // At most `r_usdc`, so it fits.
    Some((gross * u128::from(10_000 - fee_bps) / 10_000) as u64)
}

/// The same as a price: USDC atoms per `PX_SCALE` token atoms, rounded
/// down. `None` when `q` or the pool is empty, or the price does not fit.
///
/// This assumes one constant-product pool. Concentrated liquidity pays more
/// near the current price, so for such pools this understates what dumping
/// would return.
pub fn dump_px(q: u64, r_token: u64, r_usdc: u64, fee_bps: u16) -> Option<u64> {
    let out = dump_out(q, r_token, r_usdc, fee_bps)?;
    u64::try_from(u128::from(out) * u128::from(PX_SCALE) / u128::from(q)).ok()
}

/// 7 `init_ref` (rollup; the reporter): `[reporter (s,w), config, payer (w),
/// ref (w), system_program, magic_vault (w), magic_program]`, then, once the
/// payer holds a nonce, the board at that nonce; data `nonce [8]` (random,
/// not all zeros).
///
/// The board is `["ref", nonce]` and the payer keeps the nonce
/// (`Payer.ref_nonce`), so its address is unknown until this runs: anyone
/// who funds an ephemeral account's address on Solana first blocks it for
/// good, and a fixed `["ref"]` could be blocked that way. An address someone
/// did fund is refused (`AddressTaken`): send again with a fresh nonce. A
/// second board is refused (`AlreadyInitialized`) while the one at the
/// payer's nonce exists; one the rollup lost (a restart) is made again at a
/// fresh nonce, the old one being public.
///
/// In rollup mode the board is a MagicBlock ephemeral account sponsored by
/// the payer: it exists only in the rollup. In local mode it is an ordinary
/// program account paid by the reporter.
pub fn init_ref(program_id: &Address, accounts: &[AccountView], data: &mut Reader) -> ProgramResult {
    let [reporter, config, payer, board, _system, magic_vault, magic_program, rest @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let nonce = magicblock::read_nonce(data)?;
    let state = load_config(config, program_id)?;
    if !reporter.is_signer() || reporter.address().to_bytes() != state.reporter {
        return Err(Error::Unauthorized.into());
    }
    let (kept, pb) = {
        let p = load_payer(payer, program_id)?;
        (p.ref_nonce, [p.bump])
    };
    if kept != [0; 8] {
        let [current, ..] = rest else {
            return Err(ProgramError::NotEnoughAccountKeys);
        };
        if *current.address() != Address::find_program_address(&[REF_SEED, &kept], program_id).0 {
            return Err(KitError::InvalidAccount.into());
        }
        if current.owned_by(program_id) {
            return Err(KitError::AlreadyInitialized.into());
        }
    }
    let (address, bump) = Address::find_program_address(&[REF_SEED, &nonce], program_id);
    if *board.address() != address {
        return Err(KitError::InvalidAccount.into());
    }
    let b = [bump];
    let board_seeds = seeds!(REF_SEED, &nonce, &b);
    let board_signer = Signer::from(&board_seeds);
    if state.rollup() {
        let payer_seeds = seeds!(PAYER_SEED, &pb);
        magicblock::create_ephemeral(
            payer,
            board,
            magic_vault,
            magic_program,
            RefBoard::LEN as u32,
            &[Signer::from(&payer_seeds), board_signer],
        )?;
    } else {
        create_pda(reporter, board, RefBoard::LEN, program_id, &[board_signer])?;
    }
    init_header::<RefBoard>(bytes_mut(board), bump)?;
    load_payer(payer, program_id)?.ref_nonce = nonce;
    Ok(())
}

/// 8 `post_ref` (rollup; the reporter): `[reporter (s), config, ref (w),
/// payer]` (the payer names the board's nonce), data `index u8, mint [32], mid_px u64, confidence u64, r_token u64,
/// r_usdc u64, fee_bps u16, publish_time i64`.
///
/// The mid price goes through the kit's `check_post` with `REF_CAPS`. A slot
/// takes another token only once its value is older than `REF_MAX_AGE`, so
/// switching tokens back and forth cannot dodge the move cap while an
/// auction could still open on the value.
pub fn post_ref(program_id: &Address, accounts: &[AccountView], data: &mut Reader) -> ProgramResult {
    let [reporter, config, board, payer, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let index = usize::from(data.u8()?);
    let mint = data.key()?;
    let mid_px = data.u64()?;
    let confidence = data.u64()?;
    let r_token = data.u64()?;
    let r_usdc = data.u64()?;
    let fee_bps = data.u16()?;
    let publish_time = data.i64()?;
    let state = load_config(config, program_id)?;
    if !reporter.is_signer() || reporter.address().to_bytes() != state.reporter {
        return Err(Error::Unauthorized.into());
    }
    let value = i64::try_from(mid_px).map_err(|_| Error::InvalidParameter)?;
    if index >= REF_SLOTS || mint == [0; 32] || r_token == 0 || r_usdc == 0 || fee_bps >= 10_000 {
        return Err(Error::InvalidParameter.into());
    }
    let board = load_ref_mut(board, payer, program_id)?;
    let now = now()?;
    let slot = &mut board.slots[index];
    if slot.mint != mint {
        if slot.mint != [0; 32] && slot.slot.is_fresh(now, REF_MAX_AGE) {
            return Err(Error::InvalidParameter.into());
        }
        slot.mint = mint;
        slot.slot = Slot::default();
    }
    slot.slot
        .post(value, confidence, publish_time, now, &REF_CAPS)?;
    slot.r_token = r_token;
    slot.r_usdc = r_usdc;
    slot.fee_bps = fee_bps;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1,000 tokens (9 decimals) against 1,000 USDC (6 decimals): mid 1.00.
    const R_TOKEN: u64 = 1_000_000_000_000;
    const R_USDC: u64 = 1_000_000_000;

    #[test]
    fn dump_price_follows_the_constant_product_formula() {
        // 100 tokens: 1e9 * 1e11 / 1.1e12 = 90,909,090 (floor), less 0.30%
        // is 90,636,362 (floor), which is 906,363 per token.
        assert_eq!(dump_out(100_000_000_000, R_TOKEN, R_USDC, 30), Some(90_636_362));
        assert_eq!(dump_px(100_000_000_000, R_TOKEN, R_USDC, 30), Some(906_363));
        // No fee: 90,909,090 / 100.
        assert_eq!(dump_px(100_000_000_000, R_TOKEN, R_USDC, 0), Some(909_090));
        // A tiny sale gets almost the mid price of 1,000,000.
        assert_eq!(dump_px(1_000_000_000, R_TOKEN, R_USDC, 0), Some(999_000));
        // Selling as much as the pool holds halves the price.
        assert_eq!(dump_px(R_TOKEN, R_TOKEN, R_USDC, 0), Some(500_000));
    }

    #[test]
    fn a_larger_block_never_gets_a_better_price() {
        let mut last = u64::MAX;
        // From one token up: below that, rounding to whole USDC atoms
        // dominates the price.
        for q in [
            1_000_000_000u64,
            10_000_000_000,
            100_000_000_000,
            500_000_000_000,
            R_TOKEN,
            50 * R_TOKEN,
        ] {
            let px = dump_px(q, R_TOKEN, R_USDC, 25).unwrap();
            assert!(px <= last, "q {q}: {px} after {last}");
            last = px;
        }
    }

    #[test]
    fn the_dump_never_pays_more_than_the_pool_holds() {
        for q in [1u64, R_TOKEN, u64::MAX] {
            let out = dump_out(q, R_TOKEN, R_USDC, 0).unwrap();
            assert!(out < R_USDC, "q {q} pays {out}");
        }
        // The whole fee is taken off: 100% leaves nothing.
        assert_eq!(dump_out(R_TOKEN, R_TOKEN, R_USDC, 10_000), Some(0));
    }

    #[test]
    fn empty_inputs_and_prices_that_do_not_fit_are_refused() {
        assert_eq!(dump_px(0, R_TOKEN, R_USDC, 30), None);
        assert_eq!(dump_px(1, 0, R_USDC, 30), None);
        assert_eq!(dump_px(1, R_TOKEN, R_USDC, 10_001), None);
        // One atom against a pool of one atom and u64::MAX USDC: the price
        // per PX_SCALE atoms is beyond u64.
        assert_eq!(dump_px(1, 1, u64::MAX, 0), None);
        // An empty USDC side prices at zero.
        assert_eq!(dump_px(1_000, R_TOKEN, 0, 30), Some(0));
        // Extremes do not overflow.
        assert!(dump_out(u64::MAX, u64::MAX, u64::MAX, 0).is_some());
    }
}
