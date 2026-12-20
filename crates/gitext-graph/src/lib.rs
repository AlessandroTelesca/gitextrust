//! Revision graph lane layout.
//!
//! Pure data in, pure data out: no UI dependencies, so the layout can be unit tested headlessly.

/// Placeholder so the crate has a public item; replaced by the real modules.
pub fn crate_name() -> &'static str {
    "gitext-graph"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_is_stable() {
        assert_eq!(crate_name(), "gitext-graph");
    }
}
