//! Access to the installed `git` CLI. No UI dependencies.

mod env;
mod process;
mod runner;

pub use env::login_env;
pub use runner::{Git, GitError, GitOutput, MIN_VERSION, PROMPT_MARKER, Prompt, redact};
