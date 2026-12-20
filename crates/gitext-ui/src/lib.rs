//! Theme, fonts, icons and reusable egui widgets.

/// Placeholder so the crate has a public item; replaced by the real modules.
pub fn crate_name() -> &'static str {
    "gitext-ui"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_is_stable() {
        assert_eq!(crate_name(), "gitext-ui");
    }
}
