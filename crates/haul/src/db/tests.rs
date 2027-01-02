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

#[test]
fn ip_change_settings_defaults_and_round_trip() {
    let s = Settings::default();
    assert!(!s.restart_on_ip_change);
    assert_eq!(s.ip_change_family, IpCheckFamily::Ipv4);

    let legacy = Settings::parse("{}");
    assert!(!legacy.restart_on_ip_change);
    assert_eq!(legacy.ip_change_family, IpCheckFamily::Ipv4);

    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains(r#""restartOnIpChange":false"#));
    assert!(json.contains(r#""ipChangeFamily":"ipv4""#));
    let s2: Settings = serde_json::from_str(&json).unwrap();
    assert!(!s2.restart_on_ip_change);
    assert_eq!(s2.ip_change_family, IpCheckFamily::Ipv4);

    for (raw, expected) in [
        ("ipv4", IpCheckFamily::Ipv4),
        ("ipv6", IpCheckFamily::Ipv6),
        ("both", IpCheckFamily::Both),
    ] {
        let parsed = Settings::parse(&format!(
            r#"{{"restartOnIpChange":true,"ipChangeFamily":"{raw}"}}"#
        ));
        assert!(parsed.restart_on_ip_change);
        assert_eq!(parsed.ip_change_family, expected);
        let back = serde_json::to_value(&parsed).unwrap();
        assert_eq!(back["ipChangeFamily"], raw);
    }
}
