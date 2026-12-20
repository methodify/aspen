//! aspen-acp: agents that speak the Agent Client Protocol (ACP) v1, over
//! newline-delimited JSON-RPC on stdio (PROPOSALS-2026-12-S).
//!
//! The core speaks only stable v1 and decides behavior from what the agent
//! advertises. A [`flavor`] owns one agent's strings, environment and
//! version floor; agy (Google's Antigravity CLI) is the only flavor today.
//! Aspen keeps its own [`journal`] of every message in and out, and the
//! [`store`] reads history, usage and lineage from it.

pub mod adapter;
pub mod caps;
pub mod flavor;
pub mod journal;
pub mod native;
pub mod normalize;
pub mod session;
pub mod store;
pub mod usage;

pub use adapter::AgyAdapter;
pub use store::AcpStore;
