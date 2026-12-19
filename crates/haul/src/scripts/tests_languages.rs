//! Scripts in other languages than shell.

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use super::tests::setup;

const LONG: Duration = Duration::from_secs(60);

fn has(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

/// Not only shell: anything with a shebang is started the same way and reads the event from
/// stdin and the environment. Interpreters that are not installed are skipped.
#[tokio::test]
async fn scripts_in_other_languages_get_the_same_event() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let s = setup().await;
    let cases = [
        (
            "python3",
            "import json, os, sys\ne = json.load(sys.stdin)\n\
             print(e['event'], e['package']['name'], os.environ['HAUL_EVENT'], os.getcwd())",
        ),
        (
            "node",
            "const e = JSON.parse(require('fs').readFileSync(0, 'utf8'));\n\
             console.log(e.event, e.package.name, process.env.HAUL_EVENT, process.cwd());",
        ),
        (
            "perl",
            "use JSON::PP; local $/; my $e = decode_json(<STDIN>);\n\
             print \"$e->{event} $e->{package}{name} $ENV{HAUL_EVENT}\\n\";",
        ),
    ];
    let mut ran = 0;
    for (interpreter, code) in cases {
        if !has(interpreter) {
            eprintln!("skipped: {interpreter} is not installed");
            continue;
        }
        let name = format!("event-{interpreter}");
        let file = s.scripts.dir().join(&name);
        std::fs::write(&file, format!("#!/usr/bin/env {interpreter}\n{code}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        let run = s.run(s.scripts.find(&name).unwrap(), LONG).await;
        assert_eq!(run.outcome, "ok", "{interpreter}: {}", run.output);
        assert!(
            run.output
                .contains("package.finished Sample package package.finished"),
            "{interpreter}: {}",
            run.output
        );
        ran += 1;
    }
    eprintln!("{ran} interpreter(s) tried");
}
