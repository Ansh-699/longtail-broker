//! Broker's agent. Rules decide every number ([`rules`], [`seller`]); the
//! language model reads the owner's sentence and writes reasons ([`llm`])
//! and never holds a key.
//!
//! Tested without a network: [`rules`], [`seller`], [`chain`], [`llm`],
//! [`log`], [`report`], [`depth`], [`caps`], [`backoff`], [`orca`] and
//! [`walk`] (against the devnet pool the program's LiteSVM test swaps in and
//! what the Whirlpool program itself paid), and the pure parts of
//! [`jupiter`] and [`privy`]. Tested against a local stand-in for the RPC:
//! [`net`] (the simulating sender), [`faucet`], [`trail`] (with transactions
//! recorded on devnet), the two APIs ([`api`], [`house_api`]) and the parts
//! of [`runner`] that spend. Compiled and never run against a cluster here:
//! the loops of [`runner`] and [`bidder`] as a whole.
//!
//! The HTTP contract of both services is `agent/API.md`.

pub mod api;
pub mod backoff;
pub mod bidder;
pub mod caps;
pub mod chain;
pub mod depth;
pub mod faucet;
pub mod house_api;
pub mod jupiter;
pub mod llm;
pub mod log;
pub mod net;
pub mod orca;
pub mod privy;
pub mod report;
pub mod rules;
pub mod runner;
pub mod seller;
pub mod trail;
pub mod walk;
