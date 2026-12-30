//! Bundled fonts: Selawik (proportional UI font, metric-compatible with Segoe UI) and Cascadia
//! Mono (monospace). Both are SIL OFL 1.1, see `assets/fonts/OFL-*.txt` and the root `NOTICE.md`.
//!
//! The Avalonia port ships the same files and uses them as its defaults when no font is configured
//! (`Compat/AvaloniaFontSettings.cs:18-22`, `GitUI.Avalonia.csproj:217`).
//!
//! egui's built-in fonts stay behind them in every family as fallbacks, so emoji and symbols that
//! Selawik and Cascadia Mono lack still render. The emoji fonts (`NotoEmoji-Regular`,
//! `emoji-icon-font`) need egui's `monochrome_emoji_fonts` feature.
//!
//! What none of those has (Chinese, Japanese, Korean, Thai, Tamil) comes from the fonts of the
//! system, found through fontconfig when such a character is first drawn. A locale picks between
//! fonts that share characters, so that Chinese and Japanese get their own glyph shapes
//! ([`set_locale`]). Without libfontconfig or a fitting font the character stays a box.

use std::sync::{Arc, OnceLock};

use egui::epaint::text::{FallbackRequest, FontInsert, FontProvider};
use egui::{Context, FontData, FontDefinitions, FontFamily, Id};
use egui_system_font_provider::SystemFontProvider;

static SELAWIK_REGULAR: &[u8] = include_bytes!("../assets/fonts/Selawik-Regular.ttf");
static SELAWIK_BOLD: &[u8] = include_bytes!("../assets/fonts/Selawik-Bold.ttf");
static CASCADIA_MONO_REGULAR: &[u8] = include_bytes!("../assets/fonts/CascadiaMono-Regular.ttf");

/// Key of Selawik Regular in [`FontDefinitions::font_data`].
pub const SELAWIK: &str = "Selawik";
/// Key of Selawik Bold.
pub const SELAWIK_BOLD_NAME: &str = "Selawik-Bold";
/// Key of Cascadia Mono Regular.
pub const CASCADIA_MONO: &str = "CascadiaMono";

/// Name of the custom font family that renders bold UI text (Selawik Bold, then the usual
/// fallbacks). Use it as `FontFamily::Name(fonts::BOLD_FAMILY.into())`, or call [`bold_family`].
pub const BOLD_FAMILY: &str = "Selawik-Bold";

/// The font family for bold proportional text (e.g. the checked-out branch).
pub fn bold_family() -> FontFamily {
    FontFamily::Name(Arc::from(BOLD_FAMILY))
}

/// Build the font definitions: egui's defaults plus the bundled fonts in front.
pub fn definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        SELAWIK.to_owned(),
        Arc::new(FontData::from_static(SELAWIK_REGULAR)),
    );
    fonts.font_data.insert(
        SELAWIK_BOLD_NAME.to_owned(),
        Arc::new(FontData::from_static(SELAWIK_BOLD)),
    );
    fonts.font_data.insert(
        CASCADIA_MONO.to_owned(),
        Arc::new(FontData::from_static(CASCADIA_MONO_REGULAR)),
    );

    // Fallbacks: whatever egui already lists for the family.
    let proportional_fallbacks = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();

    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, SELAWIK.to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, CASCADIA_MONO.to_owned());

    let mut bold = vec![SELAWIK_BOLD_NAME.to_owned(), SELAWIK.to_owned()];
    // Skip the entry we just inserted at the front of the proportional list in `proportional_fallbacks`
    // (it was cloned before the insert, so it only holds egui's own fonts).
    bold.extend(proportional_fallbacks);
    // Selawik and egui's proportional fonts have no arrows (the ahead/behind counts).
    bold.push(CASCADIA_MONO.to_owned());
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .push(CASCADIA_MONO.to_owned());
    fonts.families.insert(bold_family(), bold);
    fonts
}

/// Install Selawik and Cascadia Mono into the context. Call once at start-up.
pub fn install(ctx: &Context) {
    ctx.set_fonts(definitions());
    // Tests install the fonts anew on every pass, and a language's choice stays.
    if ctx.data(|d| d.get_temp::<Arc<SystemFonts>>(system_fonts_id()).is_none()) {
        set_locale(ctx, None);
    }
}

/// Where the context keeps the provider it was given last.
fn system_fonts_id() -> Id {
    Id::unique("gitext_system_fonts")
}

/// Take the system fonts for the language `locale` (a BCP 47 tag such as `ja` or `zh-Hant`) from
/// now on; `None` follows the system's locale and reads no fonts before one is needed. With a
/// locale the fonts are listed at once, on a thread of their own.
pub fn set_locale(ctx: &Context, locale: Option<&str>) -> Arc<SystemFonts> {
    // Setting the providers again would read every font anew and repaint.
    let current = ctx.data(|d| d.get_temp::<Arc<SystemFonts>>(system_fonts_id()));
    if let Some(current) = current.filter(|c| c.locale.as_deref() == locale) {
        return current;
    }
    let fonts = Arc::new(SystemFonts {
        locale: locale.map(str::to_owned),
        provider: OnceLock::new(),
    });
    if locale.is_some() {
        fonts.provider();
    }
    let provider: Arc<dyn FontProvider> = fonts.clone();
    ctx.set_font_providers(vec![provider]);
    ctx.data_mut(|d| d.insert_temp(system_fonts_id(), fonts.clone()));
    fonts
}

/// Start listing the fonts of the system, on a thread of their own, before one is needed: a
/// lookup waits for the list.
pub fn list_ahead(ctx: &Context) {
    if let Some(fonts) = ctx.data(|d| d.get_temp::<Arc<SystemFonts>>(system_fonts_id())) {
        fonts.provider();
    }
}

/// The fonts of the system, listed when first asked for.
pub struct SystemFonts {
    locale: Option<String>,
    provider: OnceLock<SystemFontProvider>,
}

impl SystemFonts {
    /// Whether the system has a font for every character of `text` beyond ASCII. Waits for the
    /// list of the fonts.
    pub fn covers(&self, text: &str) -> bool {
        text.chars()
            .filter(|c| !c.is_ascii() && !c.is_whitespace())
            .all(|c| {
                let mut bytes = [0; 4];
                let request = FallbackRequest {
                    cluster: c.encode_utf8(&mut bytes),
                    family: &FontFamily::Proportional,
                };
                self.font_for(&request).is_some()
            })
    }

    fn provider(&self) -> &SystemFontProvider {
        self.provider.get_or_init(|| {
            let provider = SystemFontProvider::new();
            match &self.locale {
                Some(locale) => provider.with_locale(Some(locale)),
                None => provider,
            }
        })
    }
}

impl FontProvider for SystemFonts {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        self.provider().font_for(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_put_bundled_fonts_first_and_keep_fallbacks() {
        let fonts = definitions();
        let prop = &fonts.families[&FontFamily::Proportional];
        assert_eq!(prop[0], SELAWIK);
        assert!(prop.len() > 1, "egui's default fonts stay as fallbacks");
        let mono = &fonts.families[&FontFamily::Monospace];
        assert_eq!(mono[0], CASCADIA_MONO);
        assert!(mono.len() > 1);
        let bold = &fonts.families[&bold_family()];
        assert_eq!(bold[0], SELAWIK_BOLD_NAME);
        for name in [SELAWIK, SELAWIK_BOLD_NAME, CASCADIA_MONO] {
            assert!(fonts.font_data.contains_key(name), "{name} missing");
        }
    }

    #[test]
    fn every_family_falls_back_to_the_emoji_fonts() {
        let fonts = definitions();
        for family in [
            FontFamily::Monospace,
            FontFamily::Proportional,
            bold_family(),
        ] {
            let names = &fonts.families[&family];
            for emoji in ["NotoEmoji-Regular", "emoji-icon-font"] {
                let at = names.iter().position(|n| n == emoji);
                assert!(at.is_some_and(|i| i > 0), "{family:?}: {names:?}");
            }
        }
    }

    #[test]
    fn bundled_fonts_are_truetype() {
        for bytes in [SELAWIK_REGULAR, SELAWIK_BOLD, CASCADIA_MONO_REGULAR] {
            assert_eq!(&bytes[..4], &[0, 1, 0, 0], "not a TrueType file");
        }
    }
}

#[cfg(test)]
mod kittest_tests {
    use super::*;
    use egui::FontId;
    use egui_kittest::Harness;

    fn text_width(ctx: &Context, family: FontFamily) -> f32 {
        ctx.fonts_mut(|f| {
            f.layout_no_wrap(
                "Git Extensions".to_owned(),
                FontId::new(12.0, family),
                egui::Color32::PLACEHOLDER,
            )
            .size()
            .x
        })
    }

    #[test]
    fn install_and_theme_apply_register_the_bundled_families() {
        let mut harness = Harness::new_ui(|ui| {
            ui.label("hello");
        });
        let ctx = harness.ctx.clone();
        harness.run();
        let default_prop = text_width(&ctx, FontFamily::Proportional);
        let default_mono = text_width(&ctx, FontFamily::Monospace);

        install(&ctx);
        crate::theme::apply(&ctx, crate::theme::Theme::Light);
        harness.run();

        let families = ctx.fonts(|f| f.families());
        assert!(families.contains(&FontFamily::Proportional));
        assert!(families.contains(&FontFamily::Monospace));
        assert!(
            families.contains(&bold_family()),
            "bold family missing: {families:?}"
        );
        // Different faces have different advance widths for the same string.
        assert_ne!(text_width(&ctx, FontFamily::Proportional), default_prop);
        assert_ne!(text_width(&ctx, FontFamily::Monospace), default_mono);
        assert_ne!(
            text_width(&ctx, bold_family()),
            text_width(&ctx, FontFamily::Proportional)
        );
        // Cascadia Mono is monospace: "iiiiii" and "WWWWWW" have the same width.
        let w = |s: &str| {
            ctx.fonts_mut(|f| {
                f.layout_no_wrap(
                    s.to_owned(),
                    FontId::new(12.0, FontFamily::Monospace),
                    egui::Color32::PLACEHOLDER,
                )
                .size()
                .x
            })
        };
        assert!((w("iiiiii") - w("WWWWWW")).abs() < 0.01);
        // The symbols of the ahead/behind counts, the process window and the menu marks.
        for symbol in ['↑', '↓', '✖', '✓', '⏵', '⏷', '…'] {
            for family in [FontFamily::Proportional, bold_family()] {
                let font = FontId::new(12.0, family.clone());
                assert!(
                    ctx.fonts_mut(|f| f.has_glyph(&font, symbol)),
                    "{symbol:?} in {family:?}"
                );
            }
        }
        // Emoji as READMEs use them have a glyph in the code views too.
        for emoji in [
            '\u{1F4CD}',
            '\u{1F3AE}',
            '\u{1F3C6}',
            '\u{1F4F1}',
            '\u{1F3A8}',
        ] {
            for family in [FontFamily::Monospace, FontFamily::Proportional] {
                let font = FontId::new(12.0, family.clone());
                assert!(
                    ctx.fonts_mut(|f| f.has_glyph(&font, emoji)),
                    "{emoji:?} in {family:?}"
                );
            }
        }
    }
}
