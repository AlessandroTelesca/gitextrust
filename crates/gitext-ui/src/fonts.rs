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
//!
//! What fontconfig's generic `sans-serif` list would pick first is not always the language's
//! font: for Chinese, Japanese and Korean the font is chosen by the language ([`cjk_families`]).
//! A system font is used at its regular or its bold weight, also a variable one, whose default
//! may be the thinnest.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use egui::epaint::text::{
    FallbackRequest, FontInsert, FontPriority, FontProvider, InsertFontFamily, Tag, VariationCoords,
};
use egui::{Context, FontData, FontDefinitions, FontFamily, Id};
use egui_system_font_provider::SystemFontProvider;
use fontique::{
    Attributes, Collection, CollectionOptions, FallbackKey, FontStyle, FontWeight, FontWidth,
    GenericFamily, Language, QueryFamily, QueryStatus, Script, SourceCache, SourceCacheOptions,
};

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
    // Tests install the fonts anew on every pass, and a language's choice stays.
    match ctx.data(|d| d.get_temp::<Arc<SystemFonts>>(system_fonts_id())) {
        Some(current) => ctx.set_fonts(current.definitions()),
        None => {
            set_locale(ctx, None);
        }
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
        installed: OnceLock::new(),
    });
    if locale.is_some() {
        fonts.provider();
    }
    ctx.set_fonts(fonts.definitions());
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

/// The fonts that draw Chinese characters as a region reads them, best first.
const CJK: [(&str, &[&str]); 4] = [
    (
        "ja",
        &[
            "Noto Sans CJK JP",
            "Noto Sans JP",
            "Source Han Sans JP",
            "Source Han Sans",
            "IPAexGothic",
            "IPAGothic",
            "VL Gothic",
            "TakaoGothic",
        ],
    ),
    (
        "ko",
        &[
            "Noto Sans CJK KR",
            "Noto Sans KR",
            "Source Han Sans KR",
            "NanumGothic",
            "NanumBarunGothic",
            "UnDotum",
            "Baekmuk Gulim",
        ],
    ),
    (
        "zh-Hans",
        &[
            "Noto Sans CJK SC",
            "Noto Sans SC",
            "Source Han Sans CN",
            "Source Han Sans SC",
            "WenQuanYi Micro Hei",
            "WenQuanYi Zen Hei",
        ],
    ),
    (
        "zh-Hant",
        &[
            "Noto Sans CJK TC",
            "Noto Sans TC",
            "Source Han Sans TW",
            "Source Han Sans TC",
            "AR PL UMing TW",
        ],
    ),
];

/// Draws every script, each as it happens to: for where there is nothing better.
const LAST_RESORT: [&str; 2] = ["Droid Sans Fallback", "DejaVu Sans"];

/// Which of [`CJK`] reads as `locale` does: a BCP 47 tag, or a POSIX one such as `ja_JP.UTF-8`.
fn region(locale: &str) -> Option<&'static str> {
    let locale = locale.split(['.', '@']).next().unwrap_or_default();
    let mut parts = locale.split(['-', '_']);
    let language = parts.next().unwrap_or_default().to_ascii_lowercase();
    let traditional = parts.any(|p| {
        ["hant", "tw", "hk", "mo"]
            .iter()
            .any(|t| p.eq_ignore_ascii_case(t))
    });
    match language.as_str() {
        "ja" => Some("ja"),
        "ko" => Some("ko"),
        "zh" if traditional => Some("zh-Hant"),
        "zh" => Some("zh-Hans"),
        _ => None,
    }
}

/// The families to draw Chinese characters, kana and hangul with for `region`, best first, of
/// those `installed`. `matched` is what fontconfig answers for the language: it is taken first,
/// as the user's configuration, unless it is another region's font or one of last resort.
fn cjk_families(
    region: &str,
    matched: Option<&str>,
    mut installed: impl FnMut(&str) -> bool,
) -> Vec<String> {
    let own: &[&str] = CJK
        .iter()
        .find(|(r, _)| *r == region)
        .map_or(&[], |(_, families)| families);
    let others = |name: &str| {
        !own.contains(&name) && CJK.iter().any(|(_, families)| families.contains(&name))
    };
    let mut families: Vec<String> = own
        .iter()
        .filter(|name| installed(name))
        .map(|&name| name.to_owned())
        .collect();
    if let Some(matched) = matched {
        families.retain(|name| name != matched);
        if others(matched) || LAST_RESORT.contains(&matched) {
            families.push(matched.to_owned());
        } else {
            families.insert(0, matched.to_owned());
        }
    }
    families
}

/// Kana, hangul, Chinese characters and the punctuation and forms that come with them.
fn is_cjk(c: char) -> bool {
    matches!(
        u32::from(c),
        0x1100..=0x11FF
            | 0x2E80..=0x9FFF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7FF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
            | 0x20000..=0x3FFFF
    )
}

/// A character of the script the bundled bold font lacks and a fallback of egui's has in a
/// light weight only, for the locales that are written in it.
fn bold_gap(locale: &str) -> Option<char> {
    let language = locale.split(['-', '_', '.']).next().unwrap_or_default();
    match language {
        "be" | "bg" | "kk" | "mk" | "ru" | "sr" | "uk" => Some('Ж'),
        "el" => Some('λ'),
        _ => None,
    }
}

/// Whether [`set_locale`] has to be told of this language for its bold text to be bold.
pub fn needs_bold(locale: &str) -> bool {
    bold_gap(locale).is_some()
}

/// The locale of the process, as C programs take it.
fn process_locale() -> Option<String> {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
}

const REGULAR: f32 = 400.0;
const BOLD: f32 = 700.0;

/// The fonts installed, to choose from by name and weight.
struct Installed {
    collection: Collection,
    sources: SourceCache,
}

impl Installed {
    fn new() -> Self {
        Self {
            collection: Collection::new(CollectionOptions {
                shared: false,
                system_fonts: true,
            }),
            sources: SourceCache::new(SourceCacheOptions::default()),
        }
    }

    /// What fontconfig answers for Chinese characters in `region`.
    fn matched(&mut self, region: &str) -> Option<String> {
        // fontique treats `zh-CN` as no locale at all, `zh-SG` not.
        let locale = match region {
            "zh-Hans" => "zh-SG",
            "zh-Hant" => "zh-TW",
            other => other,
        };
        let locale = Language::parse(locale).ok()?;
        let key = FallbackKey::new(Script::from_bytes(*b"Hani"), Some(&locale));
        let id = self.collection.fallback_families(key).next()?;
        self.collection.family_name(id).map(str::to_owned)
    }

    /// The face of `family` nearest to `weight` that has `c`.
    fn face(
        &mut self,
        family: QueryFamily<'_>,
        weight: f32,
        c: char,
    ) -> Option<(String, FontData)> {
        let mut found = None;
        {
            let mut query = self.collection.query(&mut self.sources);
            query.set_families([family]);
            let weight = FontWeight::new(weight);
            query.set_attributes(Attributes::new(
                FontWidth::NORMAL,
                FontStyle::Normal,
                weight,
            ));
            query.matches_with(|font| {
                let glyph = font.charmap().and_then(|map| map.map(c));
                if glyph.is_some_and(|glyph| glyph != 0) {
                    found = Some(font.clone());
                    QueryStatus::Stop
                } else {
                    QueryStatus::Continue
                }
            });
        }
        let font = found?;
        let name = self.collection.family_name(font.family.0)?;
        let name = format!("system:{name}:{}:{}", font.family.1, font.index);
        let (blob, _) = font.blob.into_raw_parts();
        Some((name, FontData::from_blob(blob, font.index)))
    }
}

/// `data` at `weight`, if it is a variable font, under a name of its own.
fn at_weight(name: String, mut data: FontData, weight: f32) -> (String, FontData) {
    let axes = data.variation_axes();
    let Some(axis) = axes.iter().find(|axis| axis.tag == Tag::new(b"wght")) else {
        return (name, data);
    };
    let weight = weight.clamp(axis.range.min, axis.range.max);
    data.tweak.coords = VariationCoords::new([(Tag::new(b"wght"), weight)]);
    (format!("{name}:w{weight}"), data)
}

/// The fonts of the system, listed when first asked for.
pub struct SystemFonts {
    locale: Option<String>,
    provider: OnceLock<SystemFontProvider>,
    installed: OnceLock<Mutex<Installed>>,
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

    fn installed(&self) -> std::sync::MutexGuard<'_, Installed> {
        self.installed
            .get_or_init(|| Mutex::new(Installed::new()))
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The bundled fonts, with a bold system font for the script Selawik Bold lacks.
    fn definitions(&self) -> FontDefinitions {
        let mut fonts = definitions();
        let Some(sample) = self.locale.as_deref().and_then(bold_gap) else {
            return fonts;
        };
        let generic = QueryFamily::Generic(GenericFamily::SansSerif);
        if let Some((name, data)) = self.installed().face(generic, BOLD, sample) {
            let (name, data) = at_weight(name, data, BOLD);
            fonts.font_data.insert(name.clone(), Arc::new(data));
            // Behind Selawik Bold, before the light fallbacks.
            if let Some(bold) = fonts.families.get_mut(&bold_family()) {
                bold.insert(1, name);
            }
        }
        fonts
    }

    /// The font of the language for a Chinese character, kana or hangul.
    fn cjk_face(&self, c: char, weight: f32) -> Option<(String, FontData)> {
        if !is_cjk(c) {
            return None;
        }
        let region = region(&self.locale.clone().or_else(process_locale)?)?;
        let mut installed = self.installed();
        let matched = installed.matched(region);
        let families = cjk_families(region, matched.as_deref(), |name| {
            installed.collection.family_id(name).is_some()
        });
        families
            .iter()
            .find_map(|family| installed.face(QueryFamily::Named(family), weight, c))
    }
}

impl FontProvider for SystemFonts {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        let c = request.cluster.chars().next()?;
        let bold = *request.family == bold_family();
        let weight = if bold { BOLD } else { REGULAR };
        let (name, data) = match self.cjk_face(c, weight) {
            Some(face) => face,
            None => {
                let system = self.provider().font_for(request)?;
                // The bold face of the family the system takes.
                let family = bold.then(|| system.name.split(':').nth(1)).flatten();
                let heavy = family
                    .and_then(|family| self.installed().face(QueryFamily::Named(family), BOLD, c));
                heavy.unwrap_or((system.name, system.data))
            }
        };
        let (name, data) = at_weight(name, data, weight);
        Some(FontInsert {
            name,
            data,
            families: vec![InsertFontFamily {
                family: request.family.clone(),
                priority: FontPriority::Lowest,
            }],
        })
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
    fn a_chinese_japanese_or_korean_font_follows_the_language() {
        assert_eq!(region("ja_JP.UTF-8"), Some("ja"));
        assert_eq!(region("zh-Hant"), Some("zh-Hant"));
        assert_eq!(region("zh_TW"), Some("zh-Hant"));
        assert_eq!(region("zh-Hans"), Some("zh-Hans"));
        assert_eq!(region("de_DE"), None);
        let installed = [
            "Droid Sans Fallback",
            "Noto Sans CJK JP",
            "Noto Sans CJK KR",
            "Noto Sans CJK SC",
            "Noto Sans CJK TC",
        ];
        let of = |region, matched| cjk_families(region, matched, |name| installed.contains(&name));
        // Not the font of last resort that fontconfig's sans-serif list has first.
        assert_eq!(
            of("ja", Some("Droid Sans Fallback")),
            ["Noto Sans CJK JP", "Droid Sans Fallback"]
        );
        for (region, family) in [
            ("ja", "Noto Sans CJK JP"),
            ("ko", "Noto Sans CJK KR"),
            ("zh-Hans", "Noto Sans CJK SC"),
            ("zh-Hant", "Noto Sans CJK TC"),
        ] {
            assert_eq!(of(region, None), [family]);
            // Nor another region's.
            assert_eq!(of(region, Some("Noto Sans CJK KR"))[0], family);
        }
        // What the user configured for the language goes first.
        assert_eq!(
            of("ja", Some("My Gothic")),
            ["My Gothic", "Noto Sans CJK JP"]
        );
        // With nothing but that, it is taken.
        let none = cjk_families("ja", Some("Droid Sans Fallback"), |_| false);
        assert_eq!(none, ["Droid Sans Fallback"]);
        assert!(is_cjk('日') && is_cjk('の') && is_cjk('한') && is_cjk('、'));
        assert!(!is_cjk('a') && !is_cjk('Ж') && !is_cjk('ก'));
        assert!(needs_bold("ru") && needs_bold("uk") && !needs_bold("ja"));
    }

    #[test]
    fn a_language_in_cyrillic_gets_a_bold_font_before_the_light_fallbacks() {
        let fonts = SystemFonts {
            locale: Some("ru".to_owned()),
            provider: OnceLock::new(),
            installed: OnceLock::new(),
        };
        let definitions = fonts.definitions();
        let bold = &definitions.families[&bold_family()];
        assert_eq!(bold[0], SELAWIK_BOLD_NAME);
        assert!(bold[1].starts_with("system:"), "{bold:?}");
        // Latin text stays in Selawik Bold, and regular text as it was.
        let regular = &definitions.families[&FontFamily::Proportional];
        assert!(!regular.contains(&bold[1]), "{regular:?}");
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
