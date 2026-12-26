use fm_core::tools::{action_command, action_parts, Settings};
use std::path::Path;

#[test]
fn commands_survive_settings_roundtrip() {
    let mut s = Settings {
        actions: vec![
            "Čitaj = kate --encoding=utf8 %f".into(),
            "Folder = code %d".into(),
        ],
        ..Default::default()
    };
    assert_eq!(Settings::parse(&s.to_text()).actions, s.actions);
    s.actions.clear();
    assert!(Settings::parse(&s.to_text()).actions.is_empty());
}

#[test]
fn paths_remain_literal_arguments() {
    let path = "/tmp/a %d ; $(echo hi) \".txt";
    let (name, cmd) = action_command(
        r#"Test = app "two words" %f %d"#,
        Path::new("/tmp/my folder"),
        &[path.into()],
    )
    .unwrap();
    assert_eq!(name, "Test");
    assert_eq!(cmd.prog, "app");
    assert_eq!(cmd.args, ["two words", path, "/tmp/my folder"]);
}

#[test]
fn file_action_needs_exactly_one_target() {
    let dir = Path::new("/tmp");
    for files in [vec![], vec!["/a".into(), "/b".into()]] {
        assert!(action_command("Edit = kate %f", dir, &files).is_none());
        assert!(action_command("Folder = code %d", dir, &files).is_some());
    }
}

#[test]
fn reject_invalid_templates() {
    for line in [
        "= app",
        "- = app",
        "No command = ",
        "Run = %f",
        "Run = ./app",
        "A = app %x",
        "B = app \"bad",
        "A = app\naction = app",
    ] {
        assert!(action_parts(line).is_none(), "{line}");
    }
    assert!(Settings::parse("action = bad").actions.is_empty());
}
