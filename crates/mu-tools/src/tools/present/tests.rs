use super::picture::test_png;
use super::*;
use crate::permissions::{Permissions, Verdict};
use crate::tools::ToolCtx;
use mu_base::config::MuPermissions;
use mu_base::permissions::{Action, ApprovalScope, PermissionMode, Rule, RuleSet};
use mu_base::present::THUMB_EDGE;
use mu_base::tool::ToolOutput;
use mu_testutil::{TempDir, block_on, repo};
use std::path::PathBuf;
use std::rc::Rc;

struct Fx {
    tools: Tools,
    perms: Rc<Permissions>,
    root: TempDir,
}

fn setup(mode: PermissionMode, rules: Vec<(String, Rule)>) -> Fx {
    mu_testutil::home();
    let root = repo();
    let perms = Rc::new(Permissions::new(&MuPermissions { mode, readonly_bash: true, rules: RuleSet(rules) }));
    block_on(perms.ensure_project(&root, &mut Vec::new()));
    let mut tools = Tools::for_test();
    tools.cwd = root.to_path_buf();
    tools.permissions = perms.clone();
    Fx { tools, perms, root }
}

fn outside(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mu-present-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn call(t: &Tools, args: Value) -> ToolOutput {
    block_on(t.call("present", &args, &ctx()))
}

fn ctx() -> ToolCtx {
    let (events, _rx) = tokio::sync::mpsc::unbounded_channel();
    ToolCtx {
        events,
        cancel: CancellationToken::new(),
        call_id: "present".into(),
        mode: None,
        wait_interrupt: None,
        command_secret: None,
    }
}

fn shown(t: &Tools, args: Value) -> (ToolOutput, Presented) {
    let out = call(t, args);
    assert!(!out.is_error, "{}", out.text);
    let p = out.presented().expect("a record");
    (out, p)
}

fn blob(t: &Tools, hash: &str) -> Vec<u8> {
    std::fs::read(blobs::blob_path_in(&t.home, hash).expect("blob is stored")).unwrap()
}

fn md_with_pictures(f: &Fx, pictures: &[&str]) {
    let body: String = pictures.iter().map(|p| format!("![fig]({p})\n\n")).collect();
    std::fs::write(f.root.join("r.md"), format!("# Report\n\n{body}end\n")).unwrap();
}

#[test]
fn an_image_is_snapshotted_with_a_bounded_thumbnail_and_a_small_result() {
    let f = setup(PermissionMode::Ask, vec![]);
    let png = test_png(2400, 1500);
    std::fs::write(f.root.join("big.png"), &png).unwrap();
    let (out, p) = shown(&f.tools, json!({"items":[{"title":"Latency","path":"big.png","caption":"p99 by region"}]}));
    let it = &p.items[0];
    assert_eq!((it.kind, it.title.as_str(), it.caption.as_str()), (ItemKind::Image, "Latency", "p99 by region"));
    assert_eq!((it.width, it.height, it.bytes, it.mime.as_str()), (2400, 1500, png.len() as u64, "image/png"));
    assert_eq!(blob(&f.tools, &it.blob), png, "the original is kept byte for byte");
    let thumb = it.thumb.as_ref().unwrap();
    assert_eq!((thumb.width, thumb.height), (THUMB_EDGE, 400), "fits the edge and keeps the aspect");
    let tb = blob(&f.tools, &thumb.blob);
    assert!(tb.len() <= mu_base::present::THUMB_MAX_BYTES && tb.len() < png.len());
    assert_eq!(blobs::sniff(&tb), Some("image/jpeg"));
    assert!(out.text.len() < 400 && out.text.contains("\"Latency\": image 2400×1500, landscape"), "{}", out.text);
    assert!(!out.text.contains(&it.blob), "the model is not told blob names");
}

#[test]
fn the_record_is_immutable_and_survives_storage_and_the_wire() {
    let f = setup(PermissionMode::Ask, vec![]);
    let path = f.root.join("a.png");
    let first = test_png(300, 200);
    std::fs::write(&path, &first).unwrap();
    let (out, p) = shown(&f.tools, json!({"items":[{"title":"A","path":"a.png"}]}));
    std::fs::write(&path, test_png(310, 210)).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(blob(&f.tools, &p.items[0].blob), first, "later edits and deletion change nothing");
    // The session file keeps it, and a replay reads it back.
    let stored = out.stored_details_with_origin(true);
    let replay = ToolOutput::from_stored(out.text.clone(), false, stored.clone(), vec![]);
    assert_eq!(replay.presented(), Some(p.clone()));
    // So does a wire line.
    let line = serde_json::to_string(&out).unwrap();
    let back: ToolOutput = serde_json::from_str(&line).unwrap();
    assert_eq!(back.presented(), Some(p.clone()));
    assert!(!out.is_error && stored.unwrap().get("muPresent").is_some());
    // Presenting the changed file again is a new record with its own blobs.
    std::fs::write(&path, test_png(310, 210)).unwrap();
    let (_, q) = shown(&f.tools, json!({"items":[{"title":"A","path":"a.png"}]}));
    assert_ne!(p.items[0].blob, q.items[0].blob);
    assert_eq!(blob(&f.tools, &p.items[0].blob), first);
}

#[test]
fn a_report_snapshots_its_relative_pictures_and_says_what_it_left_out() {
    let f = setup(PermissionMode::Ask, vec![]);
    std::fs::create_dir_all(f.root.join("figs")).unwrap();
    std::fs::write(f.root.join("figs/a b.png"), test_png(800, 400)).unwrap();
    std::fs::write(f.root.join("fig2.png"), test_png(400, 800)).unwrap();
    let md = "# R\n\n![one](figs/a%20b.png)\n\n![two](fig2.png) text\n\n![web](https://example.com/x.png)\n\n![inline](data:image/png;base64,AAAA)\n\n![abs](/etc/hostname)\n\n![gone](missing.png)\n\n- ![list](list.png)\n\n```\n![code](code.png)\n```\n";
    std::fs::write(f.root.join("r.md"), md).unwrap();
    let (out, p) = shown(&f.tools, json!({"items":[{"title":"Report","path":"r.md"}]}));
    let it = &p.items[0];
    assert_eq!((it.kind, it.mime.as_str(), it.width), (ItemKind::Report, "text/markdown", 0));
    assert_eq!(blob(&f.tools, &it.blob), md.as_bytes());
    let srcs: Vec<&str> = it.images.iter().map(|e| e.src.as_str()).collect();
    assert_eq!(srcs, ["figs/a%20b.png", "fig2.png"], "in order, by the parser's address");
    assert_eq!((it.images[0].width, it.images[0].height), (800, 400));
    assert!(blobs::blob_path_in(&f.tools.home, &it.images[1].thumb.blob).is_some());
    assert_eq!(p.notes.len(), 5, "{:?}", p.notes);
    for needle in ["external", "plain paragraph", "relative", "missing.png"] {
        assert!(p.notes.iter().any(|n| n.contains(needle)), "{needle}: {:?}", p.notes);
    }
    assert!(out.text.contains("report") && out.text.contains("2 pictures") && out.text.contains("Not shown:"));
    // The cut report lines up with the record for a client.
    let text = String::from_utf8(blob(&f.tools, &it.blob)).unwrap();
    let parts = mu_base::present::segments(&text, &it.images);
    let matched: Vec<Option<usize>> = parts
        .iter()
        .filter_map(|s| match s {
            mu_base::present::Segment::Image { image, .. } => Some(*image),
            _ => None,
        })
        .collect();
    assert_eq!(matched, [Some(0), Some(1), None, None, None, None]);
}

#[test]
fn a_report_with_a_recognized_secret_is_never_snapshotted() {
    let f = setup(PermissionMode::Yolo, vec![]);
    let dotenv = "Zq7-present-dotenv-fixture";
    let stored = "Xv3-present-stored-fixture";
    std::fs::write(f.root.join(".env"), format!("REPORT_TOKEN={dotenv}\n")).unwrap();
    mu_base::secrets::register_stored("PRESENT_TEST_KEY", stored);
    for secret in [dotenv, stored] {
        let md = format!("# Report\n\nError: {secret}\n");
        std::fs::write(f.root.join("r.md"), &md).unwrap();
        let out = call(&f.tools, json!({"items":[{"title":"R","path":"r.md"}]}));
        assert!(out.is_error && out.presented().is_none());
        assert!(out.text.contains("recognized secret") && !out.text.contains(secret));
        assert!(blobs::blob_path_in(&f.tools.home, &blobs::hash_of(md.as_bytes())).is_none());
    }
}

#[test]
fn items_are_read_under_the_gate_symlinks_included() {
    let f = setup(PermissionMode::Ask, vec![]);
    let out = outside("gate");
    std::fs::write(out.join("o.png"), test_png(40, 40)).unwrap();
    std::fs::write(f.root.join("in.png"), test_png(40, 40)).unwrap();
    std::os::unix::fs::symlink(out.join("o.png"), f.root.join("link.png")).unwrap();
    std::os::unix::fs::symlink(&out, f.root.join("dir")).unwrap();
    let check = |path: &str| f.perms.check(&f.tools, "present", &json!({"items":[{"title":"t","path":path}]}));
    assert!(matches!(check("in.png"), Verdict::Allow), "inside the project");
    let outside_path = out.join("o.png").to_string_lossy().into_owned();
    let Verdict::Ask(req) = check(&outside_path) else { panic!("outside asks") };
    assert!(req.reason.contains("outside the project"), "{}", req.reason);
    for through in ["link.png", "dir/o.png"] {
        let Verdict::Ask(req) = check(through) else { panic!("{through}: a link out of the project asks") };
        let grant = req.grant.expect("a grant");
        assert_eq!((grant.tool.as_str(), grant.patterns), ("read", vec![outside_path.clone()]), "{through}");
    }
    // A read grant, however given, covers the item, and a present grant covers a read.
    let Verdict::Ask(req) = check("link.png") else { panic!() };
    f.perms.remember(&req.grant.unwrap(), ApprovalScope::Session, false).unwrap();
    assert!(matches!(check("link.png"), Verdict::Allow));
    assert!(matches!(f.perms.check(&f.tools, "read", &json!({"path": "dir/o.png"})), Verdict::Allow));
    // One item that asks makes the call ask; a bad shape is the tool's own error.
    assert!(matches!(
        f.perms.check(
            &f.tools,
            "present",
            &json!({"items":[{"title":"a","path":"in.png"},{"title":"b","path":out.join("other.png").to_string_lossy()}]})
        ),
        Verdict::Ask(_)
    ));
    assert!(matches!(f.perms.check(&f.tools, "present", &json!({"items":"x"})), Verdict::Allow));
    std::fs::remove_dir_all(out).ok();
}

#[test]
fn a_deny_rule_for_reads_stops_the_item() {
    let rule = |p: &str| ("read".to_string(), Rule { pattern: p.into(), action: Action::Deny });
    let f = setup(PermissionMode::Yolo, vec![rule("secret/*")]);
    std::fs::create_dir_all(f.root.join("secret")).unwrap();
    std::fs::write(f.root.join("secret/s.png"), test_png(10, 10)).unwrap();
    let v = f.perms.check(&f.tools, "present", &json!({"items":[{"title":"t","path":"secret/s.png"}]}));
    assert!(matches!(v, Verdict::Deny(m) if m.contains("secret/*")));
}

#[test]
fn a_report_picture_the_gate_would_ask_about_is_skipped_until_it_is_allowed() {
    let out = outside("embed");
    std::fs::write(out.join("o.png"), test_png(60, 60)).unwrap();
    for (mode, shown_pictures) in [(PermissionMode::Ask, 0), (PermissionMode::Yolo, 1)] {
        let f = setup(mode, vec![]);
        std::os::unix::fs::symlink(out.join("o.png"), f.root.join("link.png")).unwrap();
        md_with_pictures(&f, &["link.png"]);
        let (_, p) = shown(&f.tools, json!({"items":[{"title":"R","path":"r.md"}]}));
        assert_eq!(p.items[0].images.len(), shown_pictures, "{mode:?}: {:?}", p.notes);
        assert_eq!(p.notes.iter().filter(|n| n.contains("approval")).count(), 1 - shown_pictures, "{:?}", p.notes);
    }
    // A grant for the target lets the picture in; a deny rule keeps it out even in yolo.
    let f = setup(PermissionMode::Ask, vec![]);
    std::os::unix::fs::symlink(out.join("o.png"), f.root.join("link.png")).unwrap();
    md_with_pictures(&f, &["link.png"]);
    let Verdict::Ask(req) = f.perms.check(&f.tools, "read", &json!({"path": "link.png"})) else { panic!() };
    f.perms.remember(&req.grant.unwrap(), ApprovalScope::Session, false).unwrap();
    let (_, p) = shown(&f.tools, json!({"items":[{"title":"R","path":"r.md"}]}));
    assert_eq!(p.items[0].images.len(), 1, "{:?}", p.notes);
    let deny = ("read".to_string(), Rule { pattern: format!("{}/*", out.display()), action: Action::Deny });
    let f = setup(PermissionMode::Yolo, vec![deny]);
    std::os::unix::fs::symlink(out.join("o.png"), f.root.join("link.png")).unwrap();
    md_with_pictures(&f, &["link.png"]);
    let (_, p) = shown(&f.tools, json!({"items":[{"title":"R","path":"r.md"}]}));
    assert!(p.items[0].images.is_empty() && p.notes.len() == 1, "{:?}", p.notes);
    std::fs::remove_dir_all(out).ok();
}

#[test]
fn local_report_pictures_respect_explicit_read_rules_even_in_yolo() {
    let rule = |pattern: &str, action| ("read".to_string(), Rule { pattern: pattern.into(), action });
    let f = setup(
        PermissionMode::Yolo,
        vec![rule("local://charts/linked.png", Action::Deny), rule("local://charts/review me.png", Action::Ask)],
    );
    f.tools.set_session(&uuid::Uuid::new_v4().to_string(), None);
    let local = f.tools.local_root();
    std::fs::create_dir_all(local.join("charts")).unwrap();
    std::fs::create_dir_all(local.join("reports")).unwrap();
    let denied = test_png(50, 23);
    let asks = test_png(51, 23);
    std::fs::write(local.join("charts/actual.png"), &denied).unwrap();
    std::os::unix::fs::symlink("actual.png", local.join("charts/linked.png")).unwrap();
    std::fs::write(local.join("charts/review me.png"), &asks).unwrap();
    std::fs::write(local.join("charts/ok.png"), test_png(52, 23)).unwrap();
    std::fs::write(
        local.join("reports/r.md"),
        "![](../charts/linked.png)\n\n![](../charts/review%20me.png)\n\n![](../charts/ok.png)\n",
    )
    .unwrap();

    let check = |path| f.perms.check(&f.tools, "read", &json!({"path":path}));
    assert!(matches!(check("local://charts/linked.png"), Verdict::Deny(_)));
    assert!(matches!(check("local://charts/review me.png"), Verdict::Ask(_)));
    assert!(matches!(check("local://charts/ok.png"), Verdict::Allow));
    for mode in [PermissionMode::Yolo, PermissionMode::Ask] {
        f.perms.set_mode(mode);
        let (_, p) = shown(&f.tools, json!({"items":[{"title":"R","path":"local://reports/r.md"}]}));
        assert_eq!(p.items[0].images.len(), 1, "{mode:?}: {:?}", p.notes);
        assert_eq!(p.items[0].images[0].src, "../charts/ok.png");
        assert!(p.notes.iter().any(|n| n.contains("linked.png") && n.contains("blocked")), "{:?}", p.notes);
        assert!(p.notes.iter().any(|n| n.contains("review%20me.png") && n.contains("approval")), "{:?}", p.notes);
    }
    for bytes in [denied, asks] {
        assert!(blobs::blob_path_in(&f.tools.home, &blobs::hash_of(&bytes)).is_none());
    }
}

#[test]
fn present_yields_to_the_runtime_and_cancels_queued_work() {
    use std::future::{Future, poll_fn};
    use std::task::Poll;

    let f = setup(PermissionMode::Yolo, vec![]);
    let md = "# Queued report must not be stored\n";
    std::fs::write(f.root.join("r.md"), md).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(1).build().unwrap();
    rt.block_on(async {
        let (release, occupied) = std::sync::mpsc::channel::<()>();
        let (started, ready) = tokio::sync::oneshot::channel();
        let worker = tokio::task::spawn_blocking(move || {
            let _ = started.send(());
            let _ = occupied.recv();
        });
        ready.await.unwrap();
        let ctx = ctx();
        let args = json!({"items":[{"title":"R","path":"r.md"}]});
        let mut call = std::pin::pin!(f.tools.call("present", &args, &ctx));
        assert!(poll_fn(|cx| Poll::Ready(call.as_mut().poll(cx).is_pending())).await);
        ctx.cancel.cancel();
        drop(release);
        worker.await.unwrap();
        let out = call.await;
        assert!(out.is_error && out.presented().is_none() && out.text.contains("cancelled"));
        assert!(blobs::blob_path_in(&f.tools.home, &blobs::hash_of(md.as_bytes())).is_none());
    });
}

#[test]
fn limits_are_enforced_and_name_the_fix() {
    let f = setup(PermissionMode::Yolo, vec![]);
    let err = |args: Value| {
        let o = call(&f.tools, args);
        assert!(o.is_error && o.presented().is_none(), "{}", o.text);
        o.text
    };
    std::fs::write(f.root.join("a.png"), test_png(20, 20)).unwrap();
    let item = |i: usize| json!({"title": format!("t{i}"), "path": "a.png"});
    assert!(err(json!({"items": []})).contains("1 to 8"));
    let nine: Vec<Value> = (0..9).map(item).collect();
    assert!(err(json!({"items": nine})).contains("1 to 8"));
    let eight: Vec<Value> = (0..8).map(item).collect();
    assert_eq!(shown(&f.tools, json!({"items": eight})).1.items.len(), 8);
    assert!(err(json!({"items":[{"title":"x".repeat(81),"path":"a.png"}]})).contains("title is 81"));
    assert!(err(json!({"items":[{"title":"  ","path":"a.png"}]})).contains("empty"));
    assert!(err(json!({"items":[{"title":"t","path":"a.png","caption":"c".repeat(241)}]})).contains("caption is 241"));
    assert!(err(json!({"items":[{"title":"t","path":"nope.png"}]})).contains("item 1"));
    std::fs::write(f.root.join("n.txt"), "words").unwrap();
    assert!(err(json!({"items":[{"title":"t","path":"n.txt"}]})).contains("not an image"));
    std::fs::write(f.root.join("fake.png"), b"not a picture").unwrap();
    assert!(err(json!({"items":[{"title":"t","path":"fake.png"}]})).contains("not an image"));
    let mut cut = test_png(50, 50);
    cut.truncate(60);
    std::fs::write(f.root.join("cut.png"), cut).unwrap();
    assert!(err(json!({"items":[{"title":"t","path":"cut.png"}]})).contains("not a readable"));
    // Size: 5 MB for a picture, 1 MB for a report, 40 megapixels.
    let mut big = test_png(10, 10);
    big.resize(5 * 1024 * 1024 + 1, 0);
    std::fs::write(f.root.join("big.png"), big).unwrap();
    assert!(err(json!({"items":[{"title":"t","path":"big.png"}]})).contains("too large"));
    std::fs::write(f.root.join("huge.md"), "x".repeat(1024 * 1024 + 1)).unwrap();
    assert!(err(json!({"items":[{"title":"t","path":"huge.md"}]})).contains("too large"));
    std::fs::write(f.root.join("bin.md"), b"a\0b").unwrap();
    assert!(err(json!({"items":[{"title":"t","path":"bin.md"}]})).contains("binary"));
    let wide = image::GrayImage::new(8000, 6000);
    wide.save(f.root.join("wide.png")).unwrap();
    assert!(err(json!({"items":[{"title":"t","path":"wide.png"}]})).contains("megapixels"));
    assert!(err(json!({"items":[{"title":"t","path":"."}]})).contains("not a file"));
    assert!(serde_json::from_value::<Args>(json!({"items":[{"title":"t","path":"a.png","extra":1}]})).is_err());
}

#[test]
fn pictures_per_report_per_call_and_the_record_are_bounded() {
    let f = setup(PermissionMode::Yolo, vec![]);
    for i in 0..8 {
        std::fs::write(f.root.join(format!("p{i}.png")), test_png(30 + i, 30)).unwrap();
    }
    let names: Vec<String> = (0..8).map(|i| format!("p{i}.png")).collect();
    md_with_pictures(&f, &names.iter().map(String::as_str).collect::<Vec<_>>());
    let (_, p) = shown(&f.tools, json!({"items":[{"title":"R","path":"r.md"}]}));
    assert_eq!(p.items[0].images.len(), 6);
    assert!(p.notes.iter().any(|n| n.contains("too many")), "{:?}", p.notes);
    // 12 in all, across reports.
    let items: Vec<Value> = (0..3).map(|i| json!({"title": format!("R{i}"), "path": "r.md"})).collect();
    let (_, p) = shown(&f.tools, json!({"items": items}));
    assert_eq!(p.items.iter().map(|i| i.images.len()).sum::<usize>(), 12);
    assert!(p.record_bytes() <= mu_base::present::MAX_RECORD_BYTES);
    // A record too big for a catch-up snapshot is refused rather than cut.
    let long = "p".repeat(120);
    std::fs::create_dir_all(f.root.join(&long)).unwrap();
    let mut keep = Vec::new();
    for i in 0..8 {
        let name = format!("{long}/{i}-{}.png", "n".repeat(60));
        std::fs::write(f.root.join(&name), test_png(20 + i, 20)).unwrap();
        keep.push(name);
    }
    std::fs::write(f.root.join("long.md"), keep.iter().map(|n| format!("![a]({n})\n\n")).take(6).collect::<String>())
        .unwrap();
    let items: Vec<Value> = (0..8)
        .map(|i| json!({"title": "t".repeat(80), "path": "long.md", "caption": format!("{i}{}", "c".repeat(239))}))
        .collect();
    let o = call(&f.tools, json!({"items": items}));
    assert!(o.is_error && o.text.contains("too long"), "{}", o.text);
}

#[test]
fn thumbnails_stay_under_their_size_even_for_noise_and_transparency() {
    let f = setup(PermissionMode::Yolo, vec![]);
    let noise = image::RgbaImage::from_fn(900, 600, |x, y| {
        let v = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)) as u8;
        image::Rgba([v, v.rotate_left(3), v.rotate_left(5), 200])
    });
    let mut bytes = Vec::new();
    noise.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
    std::fs::write(f.root.join("noise.png"), &bytes).unwrap();
    std::fs::write(f.root.join("tiny.png"), test_png(32, 32)).unwrap();
    let (_, p) = shown(&f.tools, json!({"items":[{"title":"n","path":"noise.png"},{"title":"s","path":"tiny.png"}]}));
    let t = p.items[0].thumb.as_ref().unwrap();
    assert_eq!(t.mime, "image/png", "transparency keeps a PNG");
    assert!(blob(&f.tools, &t.blob).len() <= mu_base::present::THUMB_MAX_BYTES);
    let s = p.items[1].thumb.as_ref().unwrap();
    assert_eq!((s.width, s.height), (32, 32), "a small picture is not enlarged");
}

#[test]
fn the_summary_flags_pictures_a_phone_cannot_read() {
    let f = setup(PermissionMode::Yolo, vec![]);
    std::fs::write(f.root.join("wide.png"), test_png(2400, 600)).unwrap();
    std::fs::write(f.root.join("tall.png"), test_png(500, 1500)).unwrap();
    std::fs::write(f.root.join("small.png"), test_png(300, 200)).unwrap();
    let (out, _) = shown(
        &f.tools,
        json!({"items":[{"title":"w","path":"wide.png"},{"title":"t","path":"tall.png"},{"title":"s","path":"small.png"}]}),
    );
    assert!(out.text.contains("very wide; too wide to read on a phone"), "{}", out.text);
    assert!(out.text.contains("very tall; too tall for one screen"), "{}", out.text);
    assert!(out.text.contains("small: it will look soft"), "{}", out.text);
}

#[test]
fn present_is_registered_with_a_short_description_and_summary() {
    let names: Vec<String> = Tools::definitions().into_iter().map(|d| d.name).collect();
    assert!(names.contains(&"present".to_string()));
    assert!(description().len() < 2600, "the description is sent with every request");
    assert_eq!(mu_base::tool_summary::summary("present", &json!({"items":[{"title":"A"},{"title":"B"}]})), "A, B");
    assert!(super::super::is_builtin("present"));
}
