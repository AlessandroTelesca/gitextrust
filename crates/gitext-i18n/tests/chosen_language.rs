//! The language chosen for the whole program. In a binary of its own: it is process-wide.

use gitext_i18n::{Language, fill, language, set_language, tr, tr_in, trf};

#[test]
fn switches_at_run_time_for_all_threads() {
    assert_eq!(language(), Language::ENGLISH);
    assert_eq!(tr("Cancel"), "Cancel");

    set_language(Language::from_code("de").expect("German"));
    let cancel: &'static str = tr("Cancel");
    assert_eq!(cancel, "Abbrechen");
    std::thread::spawn(|| assert_eq!(tr_in("FormPush", "Cancel"), "Abbrechen"))
        .join()
        .expect("thread");
    assert_eq!(trf("{0} {1:hour|hours} ago", &[&2, &2]), "vor 2 Stunden");
    assert_eq!(fill("{0}: {1:Tag|Tage}", &[&"x", &1]), "x: Tag");

    set_language(Language::from_code("fr").expect("French"));
    assert_eq!(tr("Cancel"), "Annuler");
    assert_eq!(cancel, "Abbrechen", "an earlier text stays valid");

    set_language(Language::ENGLISH);
    assert_eq!(tr("Cancel"), "Cancel");
}
