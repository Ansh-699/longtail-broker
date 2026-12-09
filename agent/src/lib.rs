//! Broker's agent. Rules decide every number ([`rules`], [`seller`]); the
//! language model reads the owner's sentence and writes reasons ([`llm`])
//! and never holds a key.

pub mod chain;
pub mod depth;
pub mod jupiter;
pub mod llm;
pub mod log;
pub mod privy;
pub mod report;
pub mod rules;
pub mod seller;
