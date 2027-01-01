//! Access to the installed `git` CLI. No UI dependencies.

mod actions;
mod askpass;
mod avatar;
mod cache;
mod compare;
mod conflict;
mod env;
mod extra;
mod forge;
mod gpg;
mod guard;
mod history;
mod insight;
mod notifications;
mod ops;
mod patch;
mod pool;
mod process;
mod program;
mod runner;
mod scan;
mod status;
mod three;
mod work;

pub use actions::{Action, Outcome, PullMode, Skip};
pub use askpass::{Asker, Question, askpass_program};
pub use cache::is_cache;
pub use compare::{Compared, Source};
pub use conflict::{Choice, Part, has_conflict_markers, is_marker, parse_conflicts, resolve};
pub use extra::{BlameLine, IGNORED_REVS, Submodule, SubmoduleState, Worktree};
pub use forge::{ReleaseText, TextSource};
pub use history::{Commit, RefKind, Reference, Remote, Reset, Search, Stash};
pub use insight::{Finished, MAX_MATCHES, MAX_RECENT, Match, ReflogEntry, SparseFile};
pub use notifications::HostNotification;
pub use ops::{Incoming, MergeMode, Preview, Proceed, RebaseAction, RebaseStep};
pub use patch::{Hunk, Line, hunks, lines_between};
pub use pool::{joined, run_pool};
pub use scan::{Found, MAX_DEPTH, normalize, scan};
pub use status::{Head, Inspection, Operation, Snapshot, Status};
pub use three::ThreeWay;
pub use work::{Apply, Area, Change, Kind, MAX_CONTENT, Saved};

pub use env::login_env;
pub use runner::{
    Git, GitError, GitOutput, MIN_VERSION, NETWORK_TIMEOUT, PROMPT_MARKER, Prompt, redact,
};
