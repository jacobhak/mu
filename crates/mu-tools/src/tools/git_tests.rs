use super::*;
use crate::permissions::{Permissions, Verdict};
use mu_base::config::MuPermissions;
use mu_base::permissions::{Action, PermissionMode, Rule, RuleSet};
use mu_testutil::{TempDir, block_on, repo, sh};
use serde_json::json;

/// A repo with `src/lib.rs` in a second commit on top of `a.txt` and `b.txt`.
fn fixture() -> (Tools, TempDir) {
    let d = repo();
    std::fs::create_dir_all(d.join("src")).unwrap();
    std::fs::write(d.join("src/lib.rs"), "fn a() {}\nfn b() {}\n").unwrap();
    sh(&d, &["add", "."]);
    sh(&d, &["commit", "-qm", "add lib"]);
    let mut t = Tools::for_test();
    t.cwd = d.to_path_buf();
    t.set_session(&uuid::Uuid::new_v4().simple().to_string(), None);
    (t, d)
}

fn read(t: &Tools, url: &str) -> mu_base::tool::ToolOutput {
    let args = serde_json::from_value(json!({ "path": url })).unwrap();
    block_on(t.read(args))
}

fn ok(t: &Tools, url: &str) -> String {
    let out = read(t, url);
    assert!(!out.is_error, "{url}: {}", out.text);
    out.text
}

#[test]
fn show_reads_files_and_directories_at_a_revision() {
    let (t, d) = fixture();
    std::fs::write(d.join("src/lib.rs"), "changed\n").unwrap();
    let text = ok(&t, "git://show/HEAD:src/lib.rs");
    assert_eq!(text, "[git://show/HEAD:src/lib.rs]\n1:fn a() {}\n2:fn b() {}");
    assert!(ok(&t, "git://show/HEAD:src/lib.rs:2+1").contains("2:fn b() {}"));
    assert!(!ok(&t, "git://show/HEAD:src/lib.rs:2+1").contains("1:fn a"));
    assert_eq!(ok(&t, "git://show/HEAD:"), "a.txt\nb.txt\nsrc/");
    assert_eq!(ok(&t, "git://show/HEAD:src/"), "lib.rs");
    assert_eq!(ok(&t, "git://show/HEAD~1:"), "a.txt\nb.txt", "src/ did not exist yet");

    let missing = read(&t, "git://show/HEAD~1:src/lib.rs");
    assert!(missing.is_error && missing.text.contains("Path not found"), "{}", missing.text);
    let unknown = read(&t, "git://show/nope:a.txt");
    assert!(unknown.is_error && unknown.text.contains("revision not found"), "{}", unknown.text);
    assert!(read(&t, "git://show/HEAD:../x").is_error);
    assert!(read(&t, "git://show/--output=x:a.txt").is_error);
}

#[test]
fn a_file_named_by_digits_is_not_taken_for_a_selector() {
    let (t, d) = fixture();
    std::fs::write(d.join("123"), "digits\n").unwrap();
    sh(&d, &["add", "."]);
    sh(&d, &["commit", "-qm", "digits"]);
    assert_eq!(ok(&t, "git://show/HEAD:123"), "[git://show/HEAD:123]\n1:digits");
}

#[test]
fn status_reports_each_bucket_and_filters_by_path() {
    let (t, d) = fixture();
    assert!(ok(&t, "git://status").contains("Clean working tree."));
    std::fs::write(d.join("a.txt"), "two\n").unwrap();
    sh(&d, &["add", "a.txt"]);
    std::fs::write(d.join("b.txt"), "two\n").unwrap();
    std::fs::write(d.join("src/new.rs"), "x\n").unwrap();
    let text = ok(&t, "git://status");
    for want in ["## Staged (1)", "- `M` `a.txt`", "## Unstaged (1)", "- `M` `b.txt`", "## Untracked (1)", "src/new.rs"]
    {
        assert!(text.contains(want), "{want}: {text}");
    }
    let only = ok(&t, "git://status?path=b.txt");
    assert!(only.contains("b.txt") && !only.contains("a.txt") && !only.contains("new.rs"), "{only}");
    assert!(!ok(&t, "git://status?untracked=no").contains("new.rs"));
}

#[test]
fn log_lists_commits_with_limit_path_grep_and_range() {
    let (t, _d) = fixture();
    let all = ok(&t, "git://log");
    assert!(all.contains("add lib") && all.contains("init"), "{all}");
    for url in ["git://log?limit=1", "git://log?path=src", "git://log?grep=LIB", "git://log/HEAD~1..HEAD"] {
        let text = ok(&t, url);
        assert!(text.contains("add lib") && !text.contains("init"), "{url}: {text}");
    }
    let older = ok(&t, "git://log/HEAD~1");
    assert!(older.contains("init") && !older.contains("add lib"), "{older}");
}

#[test]
fn diff_modes_filters_and_stat() {
    let (t, d) = fixture();
    assert!(ok(&t, "git://diff").contains("No changes."));
    std::fs::write(d.join("a.txt"), "staged\n").unwrap();
    sh(&d, &["add", "a.txt"]);
    std::fs::write(d.join("b.txt"), "unstaged\n").unwrap();

    let all = ok(&t, "git://diff");
    assert!(all.contains("+staged") && all.contains("+unstaged") && all.contains("Files changed: 2 (+2 -2)"), "{all}");
    let staged = ok(&t, "git://diff/staged");
    assert!(staged.contains("+staged") && !staged.contains("unstaged\n"), "{staged}");
    let unstaged = ok(&t, "git://diff/unstaged");
    assert!(unstaged.contains("+unstaged") && !unstaged.contains("+staged"), "{unstaged}");
    let one = ok(&t, "git://diff?path=b.txt");
    assert!(one.contains("+unstaged") && !one.contains("a.txt"), "{one}");
    let stat = ok(&t, "git://diff?stat=1");
    assert!(stat.contains("`a.txt` (+1 -1)") && !stat.contains("## Patch"), "{stat}");
    for url in ["git://diff/HEAD~1..HEAD", "git://diff/HEAD~1...HEAD", "git://diff/HEAD~1"] {
        let text = ok(&t, url);
        assert!(text.contains("+fn a() {}") && !text.contains("staged"), "{url}: {text}");
    }
}

#[test]
fn a_patch_over_64k_spills_to_an_artifact() {
    let (t, d) = fixture();
    let big: String = (0..4000).map(|i| format!("line {i:05} {}\n", "x".repeat(20))).collect();
    std::fs::write(d.join("a.txt"), &big).unwrap();
    let text = ok(&t, "git://diff");
    assert!(text.contains("`a.txt` (+4000 -1)") && !text.contains("line 00000"), "{text}");
    let (_, rest) = text.split_once("saved to `").expect("a spill URL");
    let artifact = rest.split('`').next().unwrap();
    let patch = ok(&t, &format!("{artifact}:-2"));
    assert!(patch.contains("+line 03999"), "{patch}");
}

#[test]
fn unknown_urls_and_parameters_are_refused_and_nothing_else_opens_git_urls() {
    let (t, d) = fixture();
    for url in ["git://", "git://commit/HEAD", "git://diff?nope=1", "git://diff?stat=yes", "git://log?limit=0"] {
        assert!(read(&t, url).is_error, "{url}");
    }
    let write = serde_json::from_value(json!({"path": "git://status", "content": "x"})).unwrap();
    assert!(block_on(t.write(write, None)).is_error);
    assert!(!d.join("git:").exists());
}

#[test]
fn git_urls_outside_a_repository_say_so() {
    let d = mu_testutil::tmp();
    let mut t = Tools::for_test();
    t.cwd = d.to_path_buf();
    let out = read(&t, "git://status");
    assert!(out.is_error && out.text.contains("needs a git repository"), "{}", out.text);
}

#[test]
fn permissions_judge_the_files_a_git_url_names() {
    let (t, d) = fixture();
    let deny = ("read".to_string(), Rule { pattern: "a.txt".into(), action: Action::Deny });
    let perms =
        Permissions::new(&MuPermissions { mode: PermissionMode::Ask, readonly_bash: true, rules: RuleSet(vec![deny]) });
    block_on(perms.ensure_project(&d, &mut Vec::new()));
    let check = |url: &str| perms.check(&t, "read", &json!({ "path": url }));
    assert!(matches!(check("git://status"), Verdict::Deny(_)));
    assert!(matches!(check("git://show/HEAD:src/lib.rs:1-2"), Verdict::Allow));
    for url in ["git://show/HEAD:a.txt", "git://show/HEAD:a.txt:1", "git://diff?path=a.txt"] {
        assert!(matches!(check(url), Verdict::Deny(_)), "{url}");
    }
}

#[test]
fn git_permissions_use_the_normalized_read_path() {
    let (t, d) = fixture();
    std::fs::write(d.join("123"), "digits\n").unwrap();
    sh(&d, &["add", "123"]);
    sh(&d, &["commit", "-qm", "digits"]);
    let args = json!({"path": "git://show/HEAD", "offset": 123});
    let out = block_on(t.read(serde_json::from_value(args.clone()).unwrap()));
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(out.text, "[git://show/HEAD:123]\n1:digits");

    for pattern in ["123", "git://show/HEAD:123", "git://show/HEAD"] {
        let check = |action| {
            let rules = RuleSet(vec![("read".into(), Rule { pattern: pattern.into(), action })]);
            let perms = Permissions::new(&MuPermissions { mode: PermissionMode::Ask, readonly_bash: true, rules });
            perms.check(&t, "read", &args)
        };
        let denied = matches!(check(Action::Deny), Verdict::Deny(reason) if reason.contains(pattern));
        let asked = match check(Action::Ask) {
            Verdict::Ask(req) => req.grant.is_some_and(|g| g.patterns == ["123"]),
            _ => false,
        };
        assert!(denied && asked, "rule {pattern}: expected deny and ask for 123; denied={denied}, asked={asked}");
    }
}

#[test]
fn broad_git_reads_cannot_bypass_file_rules() {
    let (mut t, d) = fixture();
    let secret = "/a/restricted/path marker\n".repeat(5000);
    std::fs::write(d.join("src/lib.rs"), secret).unwrap();
    assert!(ok(&t, "git://diff?stat=1&path=src").contains("src/lib.rs"));
    assert_eq!(ok(&t, "git://show/HEAD:src"), "lib.rs");
    let tree = sh(&d, &["rev-parse", "HEAD:src"]);
    let by_tree = format!("git://show/{}:lib.rs", tree.trim());

    for (pattern, action) in
        [("src/l?b.rs".to_string(), Action::Deny), (d.join("src/lib.rs").display().to_string(), Action::Ask)]
    {
        let rules = RuleSet(vec![("re*d".to_string(), Rule { pattern, action })]);
        t.permissions = std::rc::Rc::new(Permissions::new(&MuPermissions {
            mode: PermissionMode::Yolo,
            readonly_bash: true,
            rules,
        }));
        block_on(t.permissions.ensure_project(&d, &mut Vec::new()));
        let check = |url: &str| t.permissions.check(&t, "read", &json!({"path": url}));
        let file = check("git://show/HEAD:src/lib.rs");
        assert!(matches!((action, file), (Action::Deny, Verdict::Deny(_)) | (Action::Ask, Verdict::Ask(_))));
        assert_eq!(ok(&t, "git://show/HEAD:a.txt"), "[git://show/HEAD:a.txt]\n1:one");

        for url in ["git://status", "git://log", "git://diff", "git://diff?stat=1&path=src", "git://diff?path=b.txt"] {
            assert!(matches!(check(url), Verdict::Deny(_)), "{action:?} {url}");
        }
        for url in ["git://show/HEAD:src", "git://show/HEAD%3Asrc:lib.rs", &by_tree, "git://diff"] {
            let out = read(&t, url);
            assert!(out.is_error, "{action:?} {url}: {}", out.text);
            assert!(!out.text.contains("fn a()") && !out.text.contains("restricted/path marker"), "{}", out.text);
            if url == "git://show/HEAD:src" {
                assert!(!out.text.contains("lib.rs"), "{}", out.text);
            }
        }
        assert!(!t.artifact_dir().exists(), "restricted patch must not be spilled");
    }
}

#[test]
fn unrelated_read_rules_do_not_block_git_reports() {
    let (mut t, d) = fixture();
    let other = mu_testutil::tmp();
    let rules = [format!("{}/*", other.display()), "git://diff/*".to_string()]
        .into_iter()
        .map(|pattern| ("read".to_string(), Rule { pattern, action: Action::Deny }))
        .collect();
    t.permissions = std::rc::Rc::new(Permissions::new(&MuPermissions {
        mode: PermissionMode::Ask,
        readonly_bash: true,
        rules: RuleSet(rules),
    }));
    block_on(t.permissions.ensure_project(&d, &mut Vec::new()));
    let check = |url: &str| t.permissions.check(&t, "read", &json!({"path": url}));
    assert!(matches!(check("git://status"), Verdict::Allow));
    assert!(ok(&t, "git://status").contains("Clean working tree."));
    assert!(matches!(check("git://diff/staged"), Verdict::Deny(_)), "URL rules still apply");
}
