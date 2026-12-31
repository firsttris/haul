use super::*;

#[test]
fn one_bad_setting_keeps_the_others() {
    let s = Settings::parse(r#"{"maxParallel": 7, "maxRetries": "many", "autoExtract": false}"#);
    assert_eq!(
        (s.max_parallel, s.max_retries, s.auto_extract),
        (7, Settings::default().max_retries, false)
    );
    assert_eq!(Settings::parse("not json").max_parallel, 3);
}

/// A row from before the setting: one at a time; more than two only compete for the disk.
#[test]
fn archives_extracted_at_a_time() {
    assert_eq!(Settings::parse(r#"{"maxParallel": 7}"#).extract_at_once, 1);
    for (set, applies) in [(0, 1), (1, 1), (2, 2), (9, 2)] {
        let settings = Settings {
            extract_at_once: set,
            ..Settings::default()
        };
        assert_eq!(settings.clamp().extract_at_once, applies);
    }
}
