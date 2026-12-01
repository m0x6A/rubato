//! Slice `issues`: an issue read in full when someone opens it, with what that person may do to
//! it from Rubato, and the changes they make to it as themselves: close, reopen, remove, and an
//! edit of its title, description and labels
//! (ADR 0092, `rubato_protocol::issue_change`). A comment is posted at most once per
//! request id. Nothing of the issue is stored. Owns table `issue_comments_sent`. Names `auth`
//! (the person's token), `pins` and `queue` (what *Remove* deletes), `github_poll` (asked to
//! read GitHub after a change) and `pulls` (which repos a workspace may read) through their
//! roots.

mod change;
mod comment;
mod read;
mod store;
#[cfg(test)]
mod tests;
mod view;

pub use change::change;
pub use comment::comment;
pub use store::prune as prune_comments;
pub use view::issue_view;
