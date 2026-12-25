//! Phase 2 agent control plane (`glaze-ctl`): local-only JSON inspection, validation,
//! preview-by-default patching, fresh-state verification, atomic cross-file rollback, and undo.

pub mod cli;
pub mod desk;
pub mod docs;
pub mod mcp;
pub mod merge;
pub mod patch;
pub mod places;
pub mod pointer;
pub mod privacy;
pub mod schema;
pub mod store;
pub mod windows;
pub mod words;

#[cfg(test)]
mod tests;
