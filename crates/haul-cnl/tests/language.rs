//! The program speaks the language of the system: German, else English.

use std::process::Command;

fn run(locale: [(&str, &str); 3], args: &[&str]) -> String {
    let mut haul_cnl = Command::new(env!("CARGO_BIN_EXE_haul-cnl"));
    haul_cnl.env_remove("HAUL_SERVER").env_remove("HAUL_TOKEN");
    let out = haul_cnl.envs(locale).args(args).output().unwrap();
    String::from_utf8([out.stdout, out.stderr].concat()).unwrap()
}

#[test]
fn it_speaks_the_language_of_the_system() {
    let locale = |all, messages, lang| [("LC_ALL", all), ("LC_MESSAGES", messages), ("LANG", lang)];
    let cases = [
        (locale("", "", "de_AT.UTF-8"), true),
        (locale("", "", "en_US.UTF-8"), false),
        (locale("", "", ""), false),
        (locale("", "de_DE.UTF-8", "en_US.UTF-8"), true),
        (locale("C.UTF-8", "de_DE.UTF-8", "de_DE.UTF-8"), false),
    ];
    for (locale, german) in cases {
        let usage = run(locale, &["--help"]);
        assert_eq!(usage.contains("Verwendung:"), german, "{locale:?}: {usage}");
        assert_eq!(usage.contains("Usage:"), !german, "{locale:?}: {usage}");
        let error = run(locale, &["--nothing"]);
        assert_eq!(error.contains("unbekanntes"), german, "{locale:?}: {error}");
    }
}
