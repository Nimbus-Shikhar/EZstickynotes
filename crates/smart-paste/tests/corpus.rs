//! The classification corpus: every case asserts a full `PastePlan`.
//! Threshold-sensitive edge cases parameterize the thresholds instead of
//! relying on defaults.

use smart_paste::{classify, ClipboardData, Options, PastePlan, Thresholds};
use std::path::PathBuf;

fn plan(text: &str) -> PastePlan {
    classify(&ClipboardData::Text(text.to_string()), &Options::default())
}

fn plan_with(text: &str, t: Thresholds) -> PastePlan {
    classify(
        &ClipboardData::Text(text.to_string()),
        &Options {
            thresholds: t,
            ..Options::default()
        },
    )
}

// ------------------------------------------------------------------ prose

#[test]
fn meeting_notes_with_timestamps_stay_prose() {
    let s = "\
10:30 Standup — we talked about the launch plan and the demo
10:45 Alice walked us through the new onboarding flow
11:02 Bob will write the summary and share it with the team
11:30 Next meeting is on Thursday, same room";
    assert_eq!(plan(s), PastePlan::Prose);
}

#[test]
fn german_status_update_stays_prose() {
    let s = "\
Der Release ist fertig und die Tests sind grün. Wir haben alle \
Bugs gefixt, die aus dem letzten Sprint kamen. Das Team hat die \
Dokumentation aktualisiert und der Kunde ist zufrieden mit dem Ergebnis.";
    assert_eq!(plan(s), PastePlan::Prose);
}

#[test]
fn bullet_grocery_list_stays_prose() {
    let s = "\
- milk and eggs from the store on the corner
- bread and butter for the breakfast tomorrow
- coffee beans from the roaster near the office
- apples and oranges for the week";
    assert_eq!(plan(s), PastePlan::Prose);
}

#[test]
fn arithmetic_homework_stays_prose() {
    let s = "12 + 34 = 46\n8 * 7 = 56\n100 - 45 = 55\n9 / 3 = 3";
    assert_eq!(plan(s), PastePlan::Prose);
}

#[test]
fn math_formula_stays_prose() {
    let s = "the area of the circle is A = π r² and the sum Σ over the range gives the integral ∫";
    assert_eq!(plan(s), PastePlan::Prose);
}

#[test]
fn prose_with_parentheticals_stays_prose() {
    let s = "\
The report (which we finished last week) covers the launch and the \
onboarding (both of them went well). The team (all of us) is happy \
with the result and the customers are too.";
    assert_eq!(plan(s), PastePlan::Prose);
}

#[test]
fn mixed_prose_with_inline_code_span_stays_prose() {
    let s = "The config lives in `settings.toml` and the app reads it when the session starts.";
    assert_eq!(plan(s), PastePlan::Prose);
}

#[test]
fn two_word_paste_stays_prose() {
    assert_eq!(plan("hello there"), PastePlan::Prose);
}

// ------------------------------------------------------------------- code

#[test]
fn shell_one_liner_becomes_code() {
    assert_eq!(
        plan("sudo dnf install -y jq"),
        PastePlan::Code { lang: None }
    );
}

#[test]
fn python_snippet_becomes_code() {
    let s = "import os\nimport sys\n\ndef main():\n    print(os.getcwd())";
    assert_eq!(plan(s), PastePlan::Code { lang: Some("python") });
}

#[test]
fn yaml_config_becomes_code() {
    let s = "server:\n  host: localhost\n  ports:\n    - 8080\n    - 9090\nlogging:\n  level: info";
    assert_eq!(plan(s), PastePlan::Code { lang: Some("yaml") });
}

#[test]
fn dotenv_block_becomes_code() {
    let s = "DATABASE_URL=postgres://localhost/app\nREDIS_URL=redis://localhost:6379\nAPP_ENV=development";
    assert_eq!(plan(s), PastePlan::Code { lang: None });
}

#[test]
fn unified_diff_becomes_code() {
    let s = "@@ -12,6 +12,7 @@ fn main() {\n-    let x = 1;\n+    let x = 2;\n     println!(\"{}\", x);";
    assert_eq!(plan(s), PastePlan::Code { lang: Some("diff") });
}

#[test]
fn json_blob_becomes_code() {
    let s = r#"{"name": "ezstickynotes", "version": "0.2.0", "tags": ["gui", "notes"], "stable": true}"#;
    assert_eq!(plan(s), PastePlan::Code { lang: Some("json") });
}

#[test]
fn ini_file_becomes_code() {
    let s = "[General]\nfirst_run=false\ntheme=dark\n[Window]\nwidth=800";
    assert_eq!(plan(s), PastePlan::Code { lang: Some("ini") });
}

#[test]
fn dockerfile_becomes_code() {
    let s = "FROM fedora:41\nRUN dnf -y install cargo\nCOPY . /app\nCMD [\"./run.sh\"]";
    assert_eq!(plan(s), PastePlan::Code { lang: Some("dockerfile") });
}

#[test]
fn shebang_becomes_code() {
    let s = "#!/bin/bash\nset -euo pipefail\ncd /srv/app && ./deploy.sh --all";
    assert_eq!(plan(s), PastePlan::Code { lang: Some("sh") });
}

// --------------------------------------------------------------- markdown

#[test]
fn table_with_separator_row_is_markdown() {
    let s = "| name | amount |\n|------|--------|\n| alice | 3 |\n| bob | 5 |";
    assert_eq!(
        plan(s),
        PastePlan::Markdown { upgrade_tasks: false }
    );
}

#[test]
fn task_list_is_markdown_with_upgrade() {
    let s = "- [ ] write the report\n- [x] send the mail\n- [ ] book the room";
    assert_eq!(
        plan(s),
        PastePlan::Markdown { upgrade_tasks: true }
    );
}

#[test]
fn atx_heading_doc_is_markdown() {
    let s = "# Release notes\n\n## Fixed\n\nThe thing that broke last week is fixed now.";
    assert_eq!(
        plan(s),
        PastePlan::Markdown { upgrade_tasks: false }
    );
}

// ----------------------------------------------------------------- shapes

#[test]
fn single_url_becomes_link_card() {
    assert_eq!(
        plan("https://github.com/Nimbus-Shikhar/EZstickynotes"),
        PastePlan::LinkCard("https://github.com/Nimbus-Shikhar/EZstickynotes".into())
    );
}

#[test]
fn url_dense_prose_stays_prose() {
    let s = "\
Read https://example.com/a and https://example.com/b for the context, \
then https://example.com/c for the follow-up on the ticket we opened.";
    assert_eq!(plan(s), PastePlan::Prose);
}

#[test]
fn three_bare_paths_become_file_list() {
    let s = "/usr/bin/env\n~/Documents/notes.md\nC:\\Users\\me\\file.txt";
    assert_eq!(
        plan(s),
        PastePlan::FilePathList(vec![
            "/usr/bin/env".into(),
            "~/Documents/notes.md".into(),
            "C:\\Users\\me\\file.txt".into(),
        ])
    );
}

// ------------------------------------------------------- other inputs

#[test]
fn own_copy_is_passthrough() {
    let data = ClipboardData::OwnCopy {
        text: "def f(x):\n    return x".into(),
    };
    assert_eq!(classify(&data, &Options::default()), PastePlan::Passthrough);
}

#[test]
fn explicit_markdown_keeps_source_and_flags_tasks() {
    let data = ClipboardData::Markdown("- [ ] one\n- [ ] two".into());
    assert_eq!(
        classify(&data, &Options::default()),
        PastePlan::Markdown { upgrade_tasks: true }
    );
}

#[test]
fn html_is_stripped_then_classified() {
    let data = ClipboardData::Html {
        html: "<p>import os</p><p>import sys</p>".into(),
        plain: String::new(),
    };
    assert_eq!(
        classify(&data, &Options::default()),
        PastePlan::Code { lang: Some("python") }
    );
}

#[test]
fn plain_fallback_wins_over_html_body() {
    let data = ClipboardData::Html {
        html: "<b>ignored</b>".into(),
        plain: "just a normal sentence about the plan for today".into(),
    };
    assert_eq!(classify(&data, &Options::default()), PastePlan::Prose);
}

#[test]
fn image_defers_to_executor() {
    let data = ClipboardData::Image(smart_paste::ImageBytes {
        mime: "image/png".into(),
        bytes: vec![0x89, b'P', b'N', b'G'],
    });
    assert_eq!(
        classify(&data, &Options::default()),
        PastePlan::Image {
            ref_path: PathBuf::new()
        }
    );
}

#[test]
fn file_uris_become_file_list() {
    let data = ClipboardData::Urls(vec![
        "file:///home/me/a.txt".into(),
        "file:///home/me/b.txt".into(),
    ]);
    assert_eq!(
        classify(&data, &Options::default()),
        PastePlan::FilePathList(vec!["/home/me/a.txt".into(), "/home/me/b.txt".into()])
    );
}

#[test]
fn mixed_url_list_is_passthrough() {
    let data = ClipboardData::Urls(vec![
        "https://example.com".into(),
        "file:///home/me/b.txt".into(),
    ]);
    assert_eq!(classify(&data, &Options::default()), PastePlan::Passthrough);
}

#[test]
fn two_medium_markdown_patterns_make_markdown() {
    let s = "Use `cargo build` to compile\n> note: run it from the repo root";
    assert_eq!(
        plan(s),
        PastePlan::Markdown { upgrade_tasks: false }
    );
}

#[test]
fn plain_ordered_list_stays_prose() {
    let s = "1. we agreed on the first step for the launch\n2. the second step waits for the review";
    assert_eq!(plan(s), PastePlan::Prose);
}

// ------------------------------------------------------------------ edges

#[test]
fn length_boundary_at_min_code_length() {
    // exactly 20 chars: two import lines
    let at_limit = "import os\nimport sys";
    assert_eq!(at_limit.chars().count(), 20);
    assert_eq!(
        plan(at_limit),
        PastePlan::Code { lang: Some("python") }
    );
    // one char shorter: never code
    let under = "import os\nimport sy";
    assert_eq!(plan(under), PastePlan::Prose);
}

#[test]
fn stop_word_threshold_boundary_is_parameterized() {
    // has a strong import signal, low symbol density, stop ratio = 2/9 ≈ 0.22
    let s = "import os and sys with stuff we need";
    let mut t = Thresholds::default();
    t.stop_word_threshold = 0.10; // below ratio → veto fires → prose
    assert_eq!(plan_with(s, t.clone()), PastePlan::Prose);
    t.stop_word_threshold = 0.30; // above ratio → no veto → code
    assert_eq!(
        plan_with(s, t),
        PastePlan::Code { lang: Some("python") }
    );
}

#[test]
fn symbol_density_threshold_is_parameterized() {
    // symbols only, no other signals: density alone is a weak signal
    let s = "a := b; c := d; e := f";
    let mut t = Thresholds::default();
    t.symbol_density_threshold = 0.9; // density no longer counts → prose
    assert_eq!(plan_with(s, t.clone()), PastePlan::Prose);
    t.symbol_density_threshold = 0.1; // density counts once (1 weak < 2) → prose
    assert_eq!(plan_with(s, t.clone()), PastePlan::Prose);
    t.code_min_weak = 1; // density alone now suffices → code
    assert_eq!(plan_with(s, t), PastePlan::Code { lang: None });
}
