//! Slice `issues`: an issue read in full when someone opens it, with what that person may do to
//! it from Rubato, and the changes they make to it as themselves: close, reopen, remove, and an
//! edit of its title, description and labels
//! (ADR 0092, `rubato_protocol::issue_change`). Nothing of the issue is stored. Names `auth`
//! (the person's token), `pins` and `queue` (what *Remove* deletes), `github_poll` (asked to
//! read GitHub after a change) and `pulls` (which repos a workspace may read) through their
//! roots.

mod change;
mod read;
#[cfg(test)]
mod tests;
mod view;

pub use change::change;
pub use view::issue_view;
