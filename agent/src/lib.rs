//! Broker's agent. Rules decide every number ([`rules`], [`seller`]); the
//! language model reads the owner's sentence and writes reasons ([`llm`])
//! and never holds a key.
//!
//! Tested without a network: [`rules`], [`seller`], [`chain`], [`llm`],
//! [`log`], [`report`], [`depth`], [`orca`] (against the devnet pool the
//! program's LiteSVM test swaps in), and the pure parts of [`jupiter`],
//! [`privy`] and [`api`]. Compiled and never run: [`net`], [`runner`],
//! [`bidder`] and every HTTP call.

pub mod api;
pub mod bidder;
pub mod chain;
pub mod depth;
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
