//! The config and the program's rollup fee payer.

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};
use pinocchio_system::instructions::Transfer;
use rollup_kit::{
    account::{bytes_mut, create_pda, init_header, load_mut, require_upgrade_authority, Layout},
    magicblock::{self, DelegationTail},
    seeds, Error as KitError, Reader,
};

use crate::{error::Error, state::*};

/// Whether this build may run in rollup mode. Only the `per` build can: in
/// SPL custody the listing's token accounts are ordinary mainnet accounts,
/// which a rollup does not write, so no bid, refund or settlement could run
/// there. The placeholder build, which nobody can deploy, keeps SPL custody
/// in rollup mode for the LiteSVM tests of the commit path
/// (`runtime_rollup.rs`).
pub fn rollup_allowed(per: bool, deployable: bool) -> bool {
    per || !deployable
}

fn check_bids(mode: u8, reveal_secs: u32) -> ProgramResult {
    let ok = match mode {
        bid_mode::DIRECT => true,
        bid_mode::COMMIT_REVEAL => (1..=MAX_REVEAL_SECONDS).contains(&reveal_secs),
        _ => false,
    };
    if !ok {
        return Err(Error::InvalidParameter.into());
    }
    Ok(())
}

/// 0 `init_config` (mainnet; the program's upgrade authority, once):
/// `[admin (s,w), config (w), payer (w), system_program, program_data]`,
/// then in rollup mode one delegation tail for the payer. `program_data` is
/// this program's ProgramData account, which names the upgrade authority:
/// only that key may initialise, so nobody can init a fresh deploy first and
/// own its config. Data `validator [32]` (zero = local mode), `reporter
/// [32]`, `usdc_mint [32]`, `swap_program [32]`, `bid_mode u8`,
/// `reveal_secs u32`. A deployable build without the `per` feature refuses a
/// validator (`NeedsPrivateBuild`, see [`rollup_allowed`]).
pub fn init_config(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [admin, config, payer, system, program_data, tail @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    require_upgrade_authority(program_id, program_data, admin)?;
    let validator = data.key()?;
    let reporter = data.key()?;
    let usdc_mint = data.key()?;
    let swap_program = data.key()?;
    let mode = data.u8()?;
    let reveal_secs = data.u32()?;
    check_bids(mode, reveal_secs)?;
    if usdc_mint == [0; 32] {
        return Err(Error::InvalidParameter.into());
    }
    if validator != [0; 32] && !rollup_allowed(cfg!(feature = "per"), crate::DEPLOYABLE) {
        return Err(Error::NeedsPrivateBuild.into());
    }
    let (config_address, config_bump) = Address::find_program_address(&[CONFIG_SEED], program_id);
    let (payer_address, payer_bump) = Address::find_program_address(&[PAYER_SEED], program_id);
    if *config.address() != config_address || *payer.address() != payer_address {
        return Err(KitError::InvalidAccount.into());
    }
    let cb = [config_bump];
    create_pda(
        admin,
        config,
        Config::LEN,
        program_id,
        &[Signer::from(&seeds!(CONFIG_SEED, &cb))],
    )?;
    let state = init_header::<Config>(bytes_mut(config), config_bump)?;
    state.admin = admin.address().to_bytes();
    state.reporter = reporter;
    state.validator = validator;
    state.usdc_mint = usdc_mint;
    state.swap_program = swap_program;
    state.bid_mode = mode;
    state.reveal_secs = reveal_secs;

    let pb = [payer_bump];
    let payer_seeds = seeds!(PAYER_SEED, &pb);
    let payer_signer = Signer::from(&payer_seeds);
    create_pda(
        admin,
        payer,
        Payer::LEN,
        program_id,
        core::slice::from_ref(&payer_signer),
    )?;
    init_header::<Payer>(bytes_mut(payer), payer_bump)?;

    if validator != [0; 32] {
        // What the payer takes into the rollup to sponsor the reference board.
        Transfer {
            from: admin,
            to: payer,
            lamports: magicblock::ephemeral_rent(RefBoard::LEN),
        }
        .invoke()?;
        magicblock::delegate(
            program_id,
            payer,
            &[PAYER_SEED],
            &payer_signer,
            admin,
            system,
            &DelegationTail::parse(tail)?,
            &Address::new_from_array(validator),
        )?;
    }
    Ok(())
}

/// 1 `set_config` (mainnet; the admin): `[admin (s), config (w)]`, data
/// `new_admin [32]` (zero keeps), `reporter [32]`, `swap_program [32]`,
/// `pause u8`, `bid_mode u8`, `reveal_secs u32`. The validator and the USDC
/// mint are fixed at `init_config`: live listings depend on both.
pub fn set_config(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [admin, config, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let new_admin = data.key()?;
    let reporter = data.key()?;
    let swap_program = data.key()?;
    let pause = data.u8()?;
    let mode = data.u8()?;
    let reveal_secs = data.u32()?;
    let state = load_mut::<Config, 1>(config, &[CONFIG_SEED], program_id)?;
    if !admin.is_signer() || admin.address().to_bytes() != state.admin {
        return Err(Error::Unauthorized.into());
    }
    check_bids(mode, reveal_secs)?;
    if new_admin != [0; 32] {
        state.admin = new_admin;
    }
    state.reporter = reporter;
    state.swap_program = swap_program;
    state.pause = pause;
    state.bid_mode = mode;
    state.reveal_secs = reveal_secs;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::rollup_allowed;

    #[test]
    fn only_the_private_build_or_the_placeholder_takes_a_rollup() {
        assert!(rollup_allowed(true, true), "a deployable per build");
        assert!(rollup_allowed(true, false));
        assert!(rollup_allowed(false, false), "the placeholder, for LiteSVM");
        assert!(!rollup_allowed(false, true), "a deployable build without per");
    }
}
