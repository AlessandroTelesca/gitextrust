//! Theme, fonts, icons and reusable egui widgets that give gitextrust the look of
//! Git Extensions 6.x (light and dark theme).
//!
//! Typical start-up, from `eframe`'s creation callback:
//!
//! ```no_run
//! # fn setup(ctx: &egui::Context) {
//! gitext_ui::fonts::install(ctx);
//! gitext_ui::theme::apply(ctx, gitext_ui::theme::Theme::Light);
//! # }
//! ```
//!
//! * [`theme`]: colours ([`theme::Palette`]), metrics ([`theme::metrics`]) and [`theme::apply`].
//! * [`fonts`]: bundled Selawik (UI) and Cascadia Mono (monospace).
//! * [`icons`]: the 16x16 Git Extensions icons as an enum plus a texture cache.
//! * [`widgets`]: toolbar, toolbar buttons, splitter helpers and revision-grid ref labels.
//! * [`diff_view`]: the virtualised diff view and the "nothing to show" messages.
//! * [`text_view`]: plain file contents with line numbers and an annotation column (blame).

pub mod diff_view;
pub mod fonts;
pub mod icons;
mod intraline;
pub mod text_view;
pub mod theme;
pub mod widgets;

pub use icons::Icon;
pub use theme::{Palette, palette};
