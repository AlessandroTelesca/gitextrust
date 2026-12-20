use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use gitext_app::{GitExtApp, PLACEHOLDER_LABEL};

#[test]
fn placeholder_label_is_shown() {
    let mut app = GitExtApp::new();
    let harness = Harness::new_ui(|ui| app.ui(ui));
    harness.get_by_label(PLACEHOLDER_LABEL);
}
