//! Git CLI runner, caches, parsers and operations.
//!
//! This crate has no UI dependencies. Everything that talks to the `git` executable lives here.

/// Placeholder so the crate has a public item; replaced by the real modules.
pub fn crate_name() -> &'static str {
    "gitext-git"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_is_stable() {
        assert_eq!(crate_name(), "gitext-git");
    }
}
