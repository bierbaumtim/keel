//! Access to the installed `git` CLI. No UI dependencies.

mod actions;
mod askpass;
mod env;
mod pool;
mod process;
mod runner;
mod scan;
mod status;

pub use actions::{Action, Outcome, PullMode, Skip};
pub use askpass::{Asker, Question, askpass_program};
pub use pool::run_pool;
pub use scan::{Found, MAX_DEPTH, normalize, scan};
pub use status::{Head, Operation, Snapshot, Status};

pub use env::login_env;
pub use runner::{Git, GitError, GitOutput, MIN_VERSION, PROMPT_MARKER, Prompt, redact};
