//! The gitextrust application: the testable `GitExtApp` and the window setup used by `main`.

/// Text of the placeholder label shown until real views exist.
pub const PLACEHOLDER_LABEL: &str = "gitextrust: nothing here yet";

/// Window title.
pub const APP_TITLE: &str = "gitextrust";

/// Top-level application state.
///
/// All drawing goes through [`GitExtApp::ui`], which takes a plain `egui::Ui`, so tests can drive
/// it with `egui_kittest::Harness` without a window, display or GPU.
#[derive(Debug, Default)]
pub struct GitExtApp {}

impl GitExtApp {
    pub fn new() -> Self {
        Self::default()
    }

    /// Draw the whole application into `ui`.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        ui.label(PLACEHOLDER_LABEL);
    }
}

impl eframe::App for GitExtApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        GitExtApp::ui(self, ui);
    }
}

/// Open the native window and run until it is closed.
pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_TITLE)
            .with_app_id(APP_TITLE)
            .with_inner_size([1100.0, 720.0]),
        ..Default::default()
    };
    eframe::run_native(
        APP_TITLE,
        options,
        Box::new(|_cc| Ok(Box::new(GitExtApp::new()))),
    )
}
