//! The TLS crypto provider every client in this process uses (#391).
//!
//! rustls picks its provider from the crate features when only one is compiled in. A build of
//! the whole workspace also compiles `ring` (the server's octocrab and sqlx), and then rustls
//! cannot choose and panics on the first `wss://` connection. Installing aws-lc-rs, the one
//! reqwest already uses here, makes the choice explicit.

/// Install aws-lc-rs as the process default. Call it first in `main`; a second call, or one
/// after another provider was installed, changes nothing.
pub fn install_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}
