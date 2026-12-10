//! Every role resolved for every bundled palette, in truecolor and 256 colours, pinned in
//! `golden/palettes.txt` (`default` is the terminal's own colour; `dim` is SGR dim from the fallback).

use super::*;
use crate::golden;

const ROLES: [(Role, &str); Role::COUNT] = [
    (Role::Strong, "strong"),
    (Role::Muted, "muted"),
    (Role::Faint, "faint"),
    (Role::Thinking, "thinking"),
    (Role::Line, "line"),
    (Role::LineFaint, "line_faint"),
    (Role::Surface, "surface"),
    (Role::Selected, "selected"),
    (Role::Accent, "accent"),
    (Role::AccentSoft, "accent_soft"),
    (Role::Ok, "ok"),
    (Role::Warn, "warn"),
    (Role::Err, "err"),
    (Role::ErrSoft, "err_soft"),
    (Role::Literal, "literal"),
    (Role::Tool, "tool"),
    (Role::SynKeyword, "syn_keyword"),
    (Role::SynFunction, "syn_function"),
    (Role::SynString, "syn_string"),
    (Role::SynNumber, "syn_number"),
    (Role::SynType, "syn_type"),
    (Role::SynComment, "syn_comment"),
    (Role::SynPunct, "syn_punct"),
    (Role::Command, "command"),
    (Role::Code, "code"),
    (Role::Link, "link"),
    (Role::Heading, "heading"),
    (Role::Marker, "marker"),
    (Role::Cost, "cost"),
    (Role::Added, "added"),
    (Role::Removed, "removed"),
    (Role::AddedSpan, "added_span"),
    (Role::RemovedSpan, "removed_span"),
    (Role::Border, "border"),
    (Role::Merged, "merged"),
];

#[test]
fn every_role_of_every_bundled_palette() {
    assert!(ROLES.iter().enumerate().all(|(i, (r, _))| *r as usize == i), "ROLES follows Role's order");
    let mut out = String::new();
    for (name, text) in PALETTES {
        let pal = Palette::from_toml(text).unwrap_or_else(|e| panic!("{name}: {e}"));
        for (tier, truecolor) in [("truecolor", true), ("256", false)] {
            let (t, warnings) = Theme::build(&pal, None, truecolor, Cards::Outline);
            assert!(warnings.is_empty(), "{name}: {warnings:?}");
            out.push_str(&format!("[{name} {tier}]\n"));
            for (role, label) in ROLES {
                let s = golden::style_text(&t.fg(role));
                out.push_str(&format!("{label:<13}{}\n", if s.is_empty() { "default" } else { &s }));
            }
        }
    }
    golden::check("palettes.txt", &out);
}

#[test]
fn a_configured_accent_changes_only_the_accent_roles() {
    let pal = Palette::from_toml(PALETTES[0].1).unwrap();
    let mut out = String::new();
    for (accent, truecolor) in [(Some("#112233"), true), (Some("magenta"), true), (Some("magenta"), false)] {
        let (t, _) = Theme::build(&pal, accent, truecolor, Cards::Filled);
        out.push_str(&format!("{accent:?} truecolor={truecolor} cards={:?}\n", t.cards()));
        for role in [Role::Accent, Role::AccentSoft, Role::Selected] {
            out.push_str(&format!("  {role:?} {}\n", golden::style_text(&t.fg(role))));
        }
    }
    golden::check("palette-accent.txt", &out);
}
