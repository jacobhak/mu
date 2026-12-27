use mu_base::chart::{Chart, Kind};
use mu_base::diagram::{
    Diagram, PathCmd, Rgba, TextAnchor, TextBaseline, ThemeAppearance, VectorDiagram, VectorItem,
};
use mu_base::present::{self, Embedded, ItemKind, Presented, Segment};

use crate::{MobileClient, MobileError, failed, tools::strip};

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum RichResult {
    Presentation { items: Vec<PresentedItem>, notes: Vec<String> },
    Chart { value: NativeChart },
    Diagram { value: NativeDiagram },
}

impl RichResult {
    pub(crate) fn presentation(value: Presented) -> Option<Self> {
        if value.items.is_empty() || value.record_bytes() > present::MAX_RECORD_BYTES {
            return None;
        }
        let items = value
            .items
            .into_iter()
            .map(|item| match item.kind {
                ItemKind::Image => PresentedItem::Image {
                    picture: PresentedPicture {
                        title: strip(&item.title),
                        blob: item.blob,
                        thumbnail: item.thumb.as_ref().map(PresentedThumbnail::from),
                        mime: item.mime,
                        width: item.width,
                        height: item.height,
                    },
                    caption: strip(&item.caption),
                },
                ItemKind::Report => PresentedItem::Report {
                    report: PresentedReport {
                        title: strip(&item.title),
                        caption: strip(&item.caption),
                        blob: item.blob,
                        figures: item
                            .images
                            .into_iter()
                            .map(|image| PresentedFigure {
                                src: image.src,
                                bytes: image.bytes,
                                blob: image.blob,
                                thumbnail: PresentedThumbnail::from(&image.thumb),
                                mime: image.mime,
                                width: image.width,
                                height: image.height,
                            })
                            .collect(),
                    },
                },
            })
            .collect();
        Some(Self::Presentation { items, notes: value.notes.iter().map(|n| strip(n)).collect() })
    }

    pub(crate) fn weight(&self) -> usize {
        match self {
            Self::Presentation { .. } => present::MAX_RECORD_BYTES,
            Self::Chart { value } => value.weight(),
            Self::Diagram { value } => value.weight(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PresentedPicture {
    pub title: String,
    pub blob: String,
    pub thumbnail: Option<PresentedThumbnail>,
    pub mime: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum PresentedItem {
    Image { picture: PresentedPicture, caption: String },
    Report { report: PresentedReport },
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PresentedReport {
    pub title: String,
    pub caption: String,
    pub blob: String,
    pub figures: Vec<PresentedFigure>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PresentedFigure {
    pub src: String,
    pub bytes: u64,
    pub blob: String,
    pub thumbnail: PresentedThumbnail,
    pub mime: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PresentedThumbnail {
    pub blob: String,
    pub mime: String,
    pub width: u32,
    pub height: u32,
}

impl From<&present::Thumb> for PresentedThumbnail {
    fn from(thumb: &present::Thumb) -> Self {
        Self { blob: thumb.blob.clone(), mime: thumb.mime.clone(), width: thumb.width, height: thumb.height }
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum ReportPart {
    Markdown { text: String },
    Figure { alt: String, image: Option<PresentedPicture> },
}

fn report_parts(text: &str, figures: Vec<PresentedFigure>) -> Vec<ReportPart> {
    let images: Vec<_> = figures
        .iter()
        .map(|figure| Embedded {
            src: figure.src.clone(),
            blob: figure.blob.clone(),
            bytes: figure.bytes,
            mime: figure.mime.clone(),
            width: figure.width,
            height: figure.height,
            thumb: present::Thumb {
                blob: figure.thumbnail.blob.clone(),
                mime: figure.thumbnail.mime.clone(),
                width: figure.thumbnail.width,
                height: figure.thumbnail.height,
            },
        })
        .collect();
    present::segments(text, &images)
        .into_iter()
        .map(|part| match part {
            Segment::Markdown { text } => ReportPart::Markdown { text: strip(&text) },
            Segment::Image { alt, image, .. } => {
                let alt = strip(&alt);
                let image = image.and_then(|index| figures.get(index)).map(|figure| PresentedPicture {
                    title: if alt.is_empty() { "Illustration".into() } else { alt.chars().take(120).collect() },
                    blob: figure.blob.clone(),
                    thumbnail: Some(figure.thumbnail.clone()),
                    mime: figure.mime.clone(),
                    width: figure.width,
                    height: figure.height,
                });
                ReportPart::Figure { alt, image }
            }
        })
        .collect()
}

fn blob_reference(blob: &str) -> bool {
    blob.len() == 64 && blob.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[uniffi::export]
impl MobileClient {
    pub fn presented_thumbnail(&self, blob: String) -> Result<Vec<u8>, MobileError> {
        self.presented_image(blob, present::THUMB_MAX_BYTES)
    }

    pub fn presented_original(&self, blob: String) -> Result<Vec<u8>, MobileError> {
        self.presented_image(blob, present::MAX_IMAGE_BYTES as usize)
    }

    pub fn presented_report(&self, report: PresentedReport) -> Result<Vec<ReportPart>, MobileError> {
        let bytes = self.presented_blob(report.blob, present::REPORT_MAX_BYTES as usize)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| failed("The stored report is not UTF-8"))?;
        Ok(report_parts(text, report.figures))
    }
}

impl MobileClient {
    fn presented_blob(&self, blob: String, max: usize) -> Result<Vec<u8>, MobileError> {
        if !blob_reference(&blob) {
            return Err(failed("This item has no stored copy"));
        }
        let bytes = self.stored_bytes(blob)?;
        if bytes.len() > max {
            return Err(failed("The stored item is too large to show here"));
        }
        Ok(bytes)
    }

    fn presented_image(&self, blob: String, max: usize) -> Result<Vec<u8>, MobileError> {
        let bytes = self.presented_blob(blob, max)?;
        if mu_base::image::sniff(&bytes).is_none() {
            return Err(failed("The stored item is not a supported image"));
        }
        Ok(bytes)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Enum)]
pub enum NativeChartKind {
    Line,
    Scatter,
    Time,
    Bar,
    Spark,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct NativeChart {
    pub kind: NativeChartKind,
    pub title: String,
    pub series: Vec<ChartSeries>,
    pub bars: Vec<ChartBar>,
    pub values: Vec<f64>,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ChartSeries {
    pub name: String,
    pub points: Vec<ChartPoint>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ChartPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ChartBar {
    pub label: String,
    pub value: f64,
}

impl From<Chart> for NativeChart {
    fn from(chart: Chart) -> Self {
        let label = |text: String| strip(&text).chars().take(120).collect::<String>();
        Self {
            kind: match chart.kind {
                Kind::Line => NativeChartKind::Line,
                Kind::Scatter => NativeChartKind::Scatter,
                Kind::Time => NativeChartKind::Time,
                Kind::Bar => NativeChartKind::Bar,
                Kind::Spark => NativeChartKind::Spark,
            },
            title: chart.title.map(label).unwrap_or_default(),
            series: chart
                .series
                .into_iter()
                .map(|series| ChartSeries {
                    name: label(series.name),
                    points: series.points.into_iter().map(|(x, y)| ChartPoint { x, y }).collect(),
                })
                .collect(),
            bars: chart.bars.into_iter().map(|(name, value)| ChartBar { label: label(name), value }).collect(),
            values: chart.values,
            height: chart.height as u32,
        }
    }
}

impl NativeChart {
    pub(crate) fn weight(&self) -> usize {
        self.title.len()
            + self.values.len() * size_of::<f64>()
            + self.series.iter().map(|s| s.name.len() + s.points.len() * size_of::<ChartPoint>()).sum::<usize>()
            + self.bars.iter().map(|b| b.label.len() + size_of::<ChartBar>()).sum::<usize>()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct NativeDiagram {
    pub title: String,
    pub kind: String,
    pub source: String,
}

impl From<Diagram> for NativeDiagram {
    fn from(d: Diagram) -> Self {
        Self { title: d.title.map(|t| strip(&t)).unwrap_or_default(), kind: d.kind, source: d.source }
    }
}

impl NativeDiagram {
    pub(crate) fn weight(&self) -> usize {
        self.title.len() + self.kind.len() + self.source.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct DiagramColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: f32,
}

impl From<Rgba> for DiagramColor {
    fn from(c: Rgba) -> Self {
        Self { r: c.r, g: c.g, b: c.b, a: c.a }
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct DiagramStroke {
    pub color: DiagramColor,
    pub width: f32,
    pub dash: Vec<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Enum)]
pub enum DiagramPathCmd {
    MoveTo { x: f32, y: f32 },
    LineTo { x: f32, y: f32 },
    QuadTo { cx: f32, cy: f32, x: f32, y: f32 },
    CubicTo { c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32 },
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum DiagramTextAnchor {
    Start,
    Middle,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum DiagramTextBaseline {
    Alphabetic,
    Central,
    Middle,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum DiagramItem {
    Path { commands: Vec<DiagramPathCmd>, fill: Option<DiagramColor>, stroke: Option<DiagramStroke> },
    Text {
        x: f32,
        y: f32,
        text: String,
        font_size: f32,
        bold: bool,
        italic: bool,
        monospace: bool,
        anchor: DiagramTextAnchor,
        baseline: DiagramTextBaseline,
        color: DiagramColor,
    },
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct NativeDiagramScene {
    pub width: f32,
    pub height: f32,
    pub items: Vec<DiagramItem>,
}

impl From<VectorDiagram> for NativeDiagramScene {
    fn from(s: VectorDiagram) -> Self {
        let items = s
            .items
            .into_iter()
            .map(|item| match item {
                VectorItem::Path { commands, fill, stroke } => DiagramItem::Path {
                    commands: commands
                        .into_iter()
                        .map(|c| match c {
                            PathCmd::MoveTo([x, y]) => DiagramPathCmd::MoveTo { x, y },
                            PathCmd::LineTo([x, y]) => DiagramPathCmd::LineTo { x, y },
                            PathCmd::QuadTo([cx, cy], [x, y]) => DiagramPathCmd::QuadTo { cx, cy, x, y },
                            PathCmd::CubicTo([c1x, c1y], [c2x, c2y], [x, y]) => {
                                DiagramPathCmd::CubicTo { c1x, c1y, c2x, c2y, x, y }
                            }
                            PathCmd::Close => DiagramPathCmd::Close,
                        })
                        .collect(),
                    fill: fill.map(DiagramColor::from),
                    stroke: stroke.map(|st| DiagramStroke {
                        color: st.color.into(),
                        width: st.width,
                        dash: st.dash.map(|[a, b]| vec![a, b]).unwrap_or_default(),
                    }),
                },
                VectorItem::Text { x, y, text, font_size, bold, italic, monospace, anchor, baseline, color } => {
                    DiagramItem::Text {
                        x,
                        y,
                        text,
                        font_size,
                        bold,
                        italic,
                        monospace,
                        anchor: match anchor {
                            TextAnchor::Start => DiagramTextAnchor::Start,
                            TextAnchor::Middle => DiagramTextAnchor::Middle,
                            TextAnchor::End => DiagramTextAnchor::End,
                        },
                        baseline: match baseline {
                            TextBaseline::Alphabetic => DiagramTextBaseline::Alphabetic,
                            TextBaseline::Central => DiagramTextBaseline::Central,
                            TextBaseline::Middle => DiagramTextBaseline::Middle,
                        },
                        color: color.into(),
                    }
                }
            })
            .collect();
        Self { width: s.width, height: s.height, items }
    }
}

#[uniffi::export]
pub fn is_valid_mermaid_diagram(source: String) -> bool {
    mu_base::diagram::render_vector(&source, ThemeAppearance::Light).is_ok()
}

#[uniffi::export]
pub fn render_mermaid_diagram(source: String, dark: bool) -> Option<NativeDiagramScene> {
    let app = if dark { ThemeAppearance::Dark } else { ThemeAppearance::Light };
    mu_base::diagram::render_vector(&source, app).ok().map(NativeDiagramScene::from)
}
