//! Process adapters: PTY terminals and the structured agent adapters (conversations).

pub mod adapter;
pub mod detached;
pub mod hooks;
pub mod instructions;
pub mod launch;
pub mod log_file;
pub mod mcp;
mod output_file;
pub mod proc;
pub mod pty;

pub use pty::{Attachment, PtyError, PtyEvent, PtyManager, SCROLLBACK_BYTES, SpawnSpec};
