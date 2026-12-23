//! A markdown document parsed once: the parser's events as owned data that can be stored, sent
//! and laid out again at any width without parsing. Only what the renderer reads is kept.
use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd,
};
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Doc(pub Vec<(Ev, Range<usize>)>);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Ev {
    Start(Open),
    End(Close),
    Text(String),
    Code(String),
    Html(String),
    InlineHtml(String),
    SoftBreak,
    HardBreak,
    Rule,
    TaskListMarker(bool),
    /// An event the renderer skips (a footnote reference, math, ...).
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Alert {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Open {
    Paragraph,
    Heading(u8),
    BlockQuote,
    Alert(Alert),
    /// The language, with an optional file path for diff fences; empty for an indented block.
    CodeBlock(String),
    List(Option<u64>),
    Item,
    Table(Vec<Align>),
    TableHead,
    TableRow,
    TableCell,
    Emphasis,
    Strong,
    Strikethrough,
    Link(String),
    Image,
    /// Any other container (an HTML block, a footnote definition): its children are rendered.
    Container,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Close {
    Alert(Alert),
    Emphasis,
    Strong,
    Strikethrough,
    Image,
    Link,
    List,
    Table,
    TableHead,
    Other,
}

impl Doc {
    pub fn parse(src: &str, opts: Options) -> Doc {
        Doc(Parser::new_ext(src, opts).into_offset_iter().map(|(e, r)| (Ev::from_event(e), r)).collect())
    }
}

impl Ev {
    fn from_event(e: Event) -> Ev {
        match e {
            Event::Start(t) => Ev::Start(Open::from_tag(t)),
            Event::End(t) => Ev::End(Close::from_end(t)),
            Event::Text(s) => Ev::Text(s.into_string()),
            Event::Code(s) => Ev::Code(s.into_string()),
            Event::Html(s) => Ev::Html(s.into_string()),
            Event::InlineHtml(s) => Ev::InlineHtml(s.into_string()),
            Event::SoftBreak => Ev::SoftBreak,
            Event::HardBreak => Ev::HardBreak,
            Event::Rule => Ev::Rule,
            Event::TaskListMarker(done) => Ev::TaskListMarker(done),
            _ => Ev::Other,
        }
    }

    /// The parser event the renderer matches on, borrowing this event's text.
    pub fn event(&self) -> Event<'_> {
        match self {
            Ev::Start(o) => Event::Start(o.tag()),
            Ev::End(c) => Event::End(c.end()),
            Ev::Text(s) => Event::Text(s.as_str().into()),
            Ev::Code(s) => Event::Code(s.as_str().into()),
            Ev::Html(s) => Event::Html(s.as_str().into()),
            Ev::InlineHtml(s) => Event::InlineHtml(s.as_str().into()),
            Ev::SoftBreak => Event::SoftBreak,
            Ev::HardBreak => Event::HardBreak,
            Ev::Rule => Event::Rule,
            Ev::TaskListMarker(done) => Event::TaskListMarker(*done),
            Ev::Other => Event::FootnoteReference("".into()),
        }
    }
}

impl From<BlockQuoteKind> for Alert {
    fn from(kind: BlockQuoteKind) -> Self {
        match kind {
            BlockQuoteKind::Note => Self::Note,
            BlockQuoteKind::Tip => Self::Tip,
            BlockQuoteKind::Important => Self::Important,
            BlockQuoteKind::Warning => Self::Warning,
            BlockQuoteKind::Caution => Self::Caution,
        }
    }
}

impl From<Alert> for BlockQuoteKind {
    fn from(alert: Alert) -> Self {
        match alert {
            Alert::Note => Self::Note,
            Alert::Tip => Self::Tip,
            Alert::Important => Self::Important,
            Alert::Warning => Self::Warning,
            Alert::Caution => Self::Caution,
        }
    }
}

impl Open {
    fn from_tag(t: Tag) -> Open {
        match t {
            Tag::Paragraph => Open::Paragraph,
            Tag::Heading { level, .. } => Open::Heading(level as u8),
            Tag::BlockQuote(Some(kind)) => Open::Alert(kind.into()),
            Tag::BlockQuote(None) => Open::BlockQuote,
            Tag::CodeBlock(kind) => Open::CodeBlock(match kind {
                CodeBlockKind::Fenced(info) => {
                    let lang = super::markdown::fence_language(&info);
                    if super::diffview::is_diff_language(lang) { info.trim().to_string() } else { lang.to_string() }
                }
                CodeBlockKind::Indented => String::new(),
            }),
            Tag::List(start) => Open::List(start),
            Tag::Item => Open::Item,
            Tag::Table(aligns) => Open::Table(
                aligns
                    .into_iter()
                    .map(|a| match a {
                        Alignment::None => Align::None,
                        Alignment::Left => Align::Left,
                        Alignment::Center => Align::Center,
                        Alignment::Right => Align::Right,
                    })
                    .collect(),
            ),
            Tag::TableHead => Open::TableHead,
            Tag::TableRow => Open::TableRow,
            Tag::TableCell => Open::TableCell,
            Tag::Emphasis => Open::Emphasis,
            Tag::Strong => Open::Strong,
            Tag::Strikethrough => Open::Strikethrough,
            Tag::Link { dest_url, .. } => Open::Link(dest_url.into_string()),
            Tag::Image { .. } => Open::Image,
            _ => Open::Container,
        }
    }

    fn tag(&self) -> Tag<'_> {
        match self {
            Open::Paragraph => Tag::Paragraph,
            Open::Heading(n) => Tag::Heading {
                level: HeadingLevel::try_from(*n as usize).unwrap_or(HeadingLevel::H6),
                id: None,
                classes: Vec::new(),
                attrs: Vec::new(),
            },
            Open::BlockQuote => Tag::BlockQuote(None),
            Open::Alert(kind) => Tag::BlockQuote(Some((*kind).into())),
            Open::CodeBlock(lang) => Tag::CodeBlock(CodeBlockKind::Fenced(lang.as_str().into())),
            Open::List(start) => Tag::List(*start),
            Open::Item => Tag::Item,
            Open::Table(aligns) => Tag::Table(
                aligns
                    .iter()
                    .map(|a| match a {
                        Align::None => Alignment::None,
                        Align::Left => Alignment::Left,
                        Align::Center => Alignment::Center,
                        Align::Right => Alignment::Right,
                    })
                    .collect(),
            ),
            Open::TableHead => Tag::TableHead,
            Open::TableRow => Tag::TableRow,
            Open::TableCell => Tag::TableCell,
            Open::Emphasis => Tag::Emphasis,
            Open::Strong => Tag::Strong,
            Open::Strikethrough => Tag::Strikethrough,
            Open::Link(url) => Tag::Link {
                link_type: LinkType::Inline,
                dest_url: url.as_str().into(),
                title: "".into(),
                id: "".into(),
            },
            Open::Image => {
                Tag::Image { link_type: LinkType::Inline, dest_url: "".into(), title: "".into(), id: "".into() }
            }
            Open::Container => Tag::HtmlBlock,
        }
    }
}

impl Close {
    fn from_end(t: TagEnd) -> Close {
        match t {
            TagEnd::BlockQuote(Some(kind)) => Close::Alert(kind.into()),
            TagEnd::Emphasis => Close::Emphasis,
            TagEnd::Strong => Close::Strong,
            TagEnd::Strikethrough => Close::Strikethrough,
            TagEnd::Image => Close::Image,
            TagEnd::Link => Close::Link,
            TagEnd::List(_) => Close::List,
            TagEnd::Table => Close::Table,
            TagEnd::TableHead => Close::TableHead,
            _ => Close::Other,
        }
    }

    fn end(self) -> TagEnd {
        match self {
            Close::Alert(kind) => TagEnd::BlockQuote(Some(kind.into())),
            Close::Emphasis => TagEnd::Emphasis,
            Close::Strong => TagEnd::Strong,
            Close::Strikethrough => TagEnd::Strikethrough,
            Close::Image => TagEnd::Image,
            Close::Link => TagEnd::Link,
            Close::List => TagEnd::List(false),
            Close::Table => TagEnd::Table,
            Close::TableHead => TagEnd::TableHead,
            Close::Other => TagEnd::Paragraph,
        }
    }
}
