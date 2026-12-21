use super::artifacts::load_blob;
use super::*;
use crate::views::transcript::presentations::{Asset, Loaded, Picture, Reader, Report, Request};
use mu_base::present::{ItemKind, Presented, REPORT_MAX_BYTES};
use mu_front::block::ToolBlock;

struct Original<'a> {
    blob: &'a str,
    title: &'a str,
    mime: &'a str,
    bytes: u64,
}

fn original(record: &Presented, picture: Picture) -> Option<Original<'_>> {
    let item = record.items.get(picture.item)?;
    if let Some(n) = picture.embedded {
        let image = item.images.get(n)?;
        Some(Original { blob: &image.blob, title: &item.title, mime: &image.mime, bytes: image.bytes })
    } else {
        (item.kind == ItemKind::Image).then_some(Original {
            blob: &item.blob,
            title: &item.title,
            mime: &item.mime,
            bytes: item.bytes,
        })
    }
}

impl SessionView {
    fn presented(&self, block: BlockId) -> Option<&Presented> {
        match self.agent.entry(block)?.block.inline_tool()? {
            ToolBlock::Presented(record) => Some(record),
            _ => None,
        }
    }

    pub(super) fn first_presented_picture(&self, block: BlockId) -> Option<Picture> {
        self.presented(block)?.items.iter().enumerate().find_map(|(i, item)| match item.kind {
            ItemKind::Image => Some(Picture { item: i, embedded: None }),
            ItemKind::Report if !item.images.is_empty() => Some(Picture { item: i, embedded: Some(0) }),
            _ => None,
        })
    }

    pub(super) fn preview_presented(&mut self, block: BlockId, picture: Picture, cx: &mut Context<Self>) {
        let request = Request(block, Asset::Original(picture));
        if matches!(self.transcript.presented.loaded.get(&request), Some(Loaded::Picture(_))) {
            self.open_presented_picture(request, cx);
            return;
        }
        if self.presented(block).and_then(|record| original(record, picture)).is_none() {
            return;
        }
        self.transcript.presented.preview = Some(request);
        self.transcript.presented.loaded.remove(&request);
        self.load_presentation(request, cx);
        self.transcript.presented.changed(block);
        self.sync_units();
        cx.notify();
    }

    fn open_presented_picture(&self, Request(block, asset): Request, cx: &mut Context<Self>) {
        let Asset::Original(picture) = asset else { return };
        let Some(Original { title, mime, bytes, .. }) = self.presented(block).and_then(|p| original(p, picture)) else {
            return;
        };
        if let Some(Loaded::Picture(file)) = self.transcript.presented.loaded.get(&Request(block, asset)) {
            cx.emit(SessionEvent::QuickLookFile { file: file.clone(), title: title.into(), mime: mime.into(), bytes });
        }
    }

    pub(super) fn load_presentation(&mut self, request: Request, cx: &mut Context<Self>) {
        let state = &self.transcript.presented;
        if state.loaded.contains_key(&request) || state.waiting.contains(&request) {
            return;
        }
        let Request(block, asset) = request;
        let Some(record) = self.presented(block) else { return };
        let (blob, report) = match asset {
            Asset::Thumb(Picture { item, embedded }) => {
                let Some(item) = record.items.get(item) else { return };
                let thumb = match embedded {
                    Some(n) => item.images.get(n).map(|p| &p.thumb),
                    None => item.thumb.as_ref(),
                };
                let Some(thumb) = thumb else { return };
                (thumb.blob.clone(), None)
            }
            Asset::Original(picture) => {
                let Some(picture) = original(record, picture) else { return };
                (picture.blob.to_string(), None)
            }
            Asset::Report { item, expanded } => {
                let Some(item) = record.items.get(item).filter(|item| item.kind == ItemKind::Report) else { return };
                (item.blob.clone(), Some((item.images.clone(), expanded)))
            }
        };
        let state = &mut self.transcript.presented;
        state.waiting.insert(request);
        let epoch = state.epoch;
        let (host, home, executor) = (self.host.clone(), self.home.clone(), cx.background_executor().clone());
        cx.spawn(async move |this, cx| {
            let loaded = match (load_blob(&home, host.as_ref(), &blob, &executor).await, report) {
                (Ok(file), Some((images, expanded))) => {
                    let parsed = guard::spawn(&executor, move || {
                        let page = mu_front::artifact::read_page(&file, 0, REPORT_MAX_BYTES as usize)?;
                        if !page.is_last() {
                            return Err("The snapshot exceeds the report size limit".to_string());
                        }
                        Ok(Report::parse(&page.text, &images, expanded))
                    })
                    .await;
                    parsed.map_or_else(Loaded::Failed, |report| Loaded::Report(Rc::new(Reader::new(report))))
                }
                (Ok(file), None) => Loaded::Picture(file),
                (Err(why), _) => Loaded::Failed(why),
            };
            ux::gone::update(&this, cx, |view, cx| {
                let state = &mut view.transcript.presented;
                if state.epoch != epoch || !state.waiting.remove(&request) {
                    return;
                }
                state.loaded.insert(request, loaded);
                state.changed(block);
                if state.preview == Some(request) {
                    state.preview = None;
                    view.open_presented_picture(request, cx);
                }
                view.sync_units();
                cx.notify();
            });
        })
        .detach();
    }
}
