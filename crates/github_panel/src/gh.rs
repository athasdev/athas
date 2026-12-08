//! The GitHub client the panel calls. On the desktop these are the `github` crate's
//! functions themselves; on the web they are [`crate::relay`]'s, which ask the workspace server to
//! make the same calls with its token, and the types are the `github` crate's models (built
//! without its `native` feature).

pub use github::*;

#[cfg(target_family = "wasm")]
pub use crate::{relay::*, wire::*};
