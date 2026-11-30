//! Slice `issues`: an issue read in full when someone opens it, with what that person may do to
//! it from Rubato (ADR 0092, `rubato_protocol::issue_change`). Nothing of the issue is stored.
//! Names `auth` (the person's token), `pins` (whether the issue is pinned here) and `pulls`
//! (which repos a workspace may read) through their roots.

mod read;
#[cfg(test)]
mod tests;
mod view;

pub use view::issue_view;
