//! Phase 2 agent control plane (`glaze-ctl`): local-only JSON inspection, validation,
//! preview-by-default patching, fresh-state verification, atomic cross-file rollback, and undo.

pub mod cli;
pub mod docs;
pub mod patch;
pub mod pointer;
pub mod privacy;
pub mod schema;
pub mod store;

#[cfg(test)]
mod tests;
