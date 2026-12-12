//! The colour each content role draws in on the app's theme. mu-front's palette gives the terminal its hues; the
//! app draws with `Theme`, so this is the one place a role meets a colour. A view that paints a role as a
//! background (a card's surface, a selection) reads the matching `Theme` field itself.
use crate::theme::Theme;
use gpui::Hsla;
use mu_front::style::Role;

/// The text colour of `role`.
pub fn color(t: &Theme, role: Role) -> Hsla {
    match role {
        Role::Strong | Role::Literal | Role::Command | Role::Code | Role::Heading => t.text,
        Role::SynFunction | Role::SynType | Role::SynPunct => t.text,
        Role::Muted | Role::Thinking | Role::Tool | Role::Marker | Role::Cost => t.secondary,
        Role::Faint => t.tertiary,
        Role::Line | Role::LineFaint | Role::Border => t.separator,
        Role::Surface => t.fill,
        Role::Selected => t.selection,
        Role::Accent | Role::Link => t.accent,
        Role::AccentSoft => t.focus_ring,
        Role::Ok | Role::Added | Role::AddedSpan => t.ok,
        Role::Warn => t.warn,
        Role::Err | Role::ErrSoft | Role::Removed | Role::RemovedSpan => t.err,
        Role::SynKeyword => t.syn_keyword,
        Role::SynString => t.syn_string,
        Role::SynNumber => t.syn_number,
        Role::SynComment => t.syn_comment,
        Role::Merged => t.merged,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_role_has_a_colour() {
        let all = [
            Role::Strong,
            Role::Muted,
            Role::Faint,
            Role::Thinking,
            Role::Line,
            Role::LineFaint,
            Role::Surface,
            Role::Selected,
            Role::Accent,
            Role::AccentSoft,
            Role::Ok,
            Role::Warn,
            Role::Err,
            Role::ErrSoft,
            Role::Literal,
            Role::Tool,
            Role::SynKeyword,
            Role::SynFunction,
            Role::SynString,
            Role::SynNumber,
            Role::SynType,
            Role::SynComment,
            Role::SynPunct,
            Role::Command,
            Role::Code,
            Role::Link,
            Role::Heading,
            Role::Marker,
            Role::Cost,
            Role::Added,
            Role::Removed,
            Role::AddedSpan,
            Role::RemovedSpan,
            Role::Border,
            Role::Merged,
        ];
        let mut seen = [false; Role::COUNT];
        for r in all {
            seen[r as usize] = true;
        }
        assert!(seen.iter().all(|s| *s), "the test list misses a role");
        let t = Theme::build(0);
        assert_eq!(color(&t, Role::Ok), t.ok);
        assert_eq!(color(&t, Role::Removed), t.err);
        assert_eq!(color(&t, Role::Link), t.accent);
    }
}
