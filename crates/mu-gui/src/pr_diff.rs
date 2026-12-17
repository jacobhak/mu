//! The Files changed tile. GitHub calls are scoped to this tile; its patch rows are prepared on file changes,
//! and a cached pane virtualizes both lists.
mod form;
#[cfg(any(test, feature = "shots"))]
mod sample;
mod view;
mod write;
#[cfg(feature = "shots")]
pub(crate) use sample::{detail as sample_detail, sample, sample_review};
pub(crate) use write::ReviewUpdated;
#[cfg(test)]
mod tests;

use crate::pane::Pane;
use crate::pr_act::{self, FileScope, Reply};
use crate::pr_panel::FileTarget;
use crate::theme::Theme;
use crate::ux::{self, Note, copy};
use crate::views::diff::{EXPAND_STEP, ExpandDir, GapExpansion, ReviewRows, SplitRow};
use crate::views::line::{Line, LineEvent};
use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable, ListAlignment, ListOffset, ListState,
    Subscription, Task, Window, px,
};
use mu_front::github::{PrService, Repo};
use mu_front::keymap::Action;
use mu_front::limits;
use mu_front::text::diffview::Address;
use mu_github::{DiffSide, PrDetail, PrFile, PrFiles, Thread, ViewedState};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use write::Draft;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Whole,
    Commit,
    SinceReview,
}

impl Scope {
    const ALL: [Self; 3] = [Self::Whole, Self::Commit, Self::SinceReview];

    fn label(self) -> &'static str {
        match self {
            Self::Whole => "Whole PR",
            Self::Commit => "One commit",
            Self::SinceReview => "Since my last review",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Area {
    Files,
    Patch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FileEntry {
    Dir(String),
    File(usize),
}

#[derive(Default)]
struct Patch {
    rows: Option<ReviewRows>,
    split_rows: Vec<SplitRow>,
    /// Numbered rows only, in visual order.
    lines: Vec<(usize, Address)>,
    inline: HashMap<usize, Vec<usize>>,
    threads: Vec<(usize, usize)>,
    unplaced: Vec<usize>,
    limited: bool,
    large: bool,
    full_file: bool,
    pending: HashMap<usize, Vec<usize>>,
    unplaced_pending: Vec<usize>,
}

fn side_line(address: Address, side: &DiffSide) -> Option<usize> {
    match side {
        DiffSide::Left => address.left,
        DiffSide::Right => address.right,
    }
}

fn thread_line(thread: &Thread) -> Option<u32> {
    if thread.is_outdated { thread.original_line } else { thread.line }
}

fn patch_prefix(patch: &str, max_lines: usize, max_bytes: usize) -> &str {
    let mut end = 0;
    for line in patch.split_inclusive('\n').take(max_lines) {
        if line.len() > max_bytes - end {
            break;
        }
        end += line.len();
    }
    &patch[..end]
}

impl Patch {
    fn row_count(&self) -> usize {
        self.rows.as_ref().map_or(0, ReviewRows::len)
    }

    fn new(
        file: &PrFile,
        threads: &[Thread],
        expanded: bool,
        file_lines: Option<&[String]>,
        gap_expansions: &HashMap<usize, GapExpansion>,
        ignore_whitespace: bool,
        load_full: bool,
    ) -> Self {
        let mut data = Self::default();
        if load_full && let Some(lines) = file_lines {
            let rows = ReviewRows::from_file(&file.filename, lines);
            data.split_rows = rows.split_rows();
            data.lines.extend(rows.addresses().enumerate().filter(|(_, at)| *at != Address::default()));
            data.rows = Some(rows);
            data.full_file = true;
        } else if let Some(patch) = &file.patch {
            let (lines, bytes) = if expanded {
                (limits::PR_DIFF_MAX_LINES, limits::PR_DIFF_MAX_BYTES)
            } else {
                (limits::PR_DIFF_PREVIEW_LINES, limits::PR_DIFF_PREVIEW_BYTES)
            };
            let shown = patch_prefix(patch, lines, bytes);
            data.large = !expanded && shown.len() < patch.len();
            data.limited = expanded && shown.len() < patch.len();
            let allow_trailing = !data.large && !data.limited;
            let rows =
                ReviewRows::build(shown, &file.filename, file_lines, gap_expansions, allow_trailing, ignore_whitespace);
            data.split_rows = rows.split_rows();
            data.lines.extend(rows.addresses().enumerate().filter(|(_, at)| *at != Address::default()));
            data.rows = Some(rows);
        }
        for (i, thread) in threads.iter().enumerate() {
            if thread.path != file.filename && file.previous_filename.as_ref() != Some(&thread.path) {
                continue;
            }
            let row = thread_line(thread)
                .and_then(|line| data.lines.iter().find(|(_, at)| side_line(*at, &thread.side) == Some(line as usize)));
            match row {
                Some(&(row, _)) => {
                    data.inline.entry(row).or_default().push(i);
                    data.threads.push((row, i));
                }
                None => {
                    data.threads.push((data.row_count() + data.unplaced.len(), i));
                    data.unplaced.push(i);
                }
            }
        }
        data.threads.sort_unstable();
        data
    }
}

pub(crate) struct PrDiff {
    service: Arc<PrService>,
    repo: Repo,
    detail: PrDetail,
    t: Theme,
    focus: FocusHandle,
    km: std::rc::Rc<mu_front::keymap::Keymap>,
    hints: bool,
    pane: Entity<Pane<Self>>,
    area: Area,
    scope: Scope,
    commit: usize,
    files: Vec<PrFile>,
    file_entries: Vec<FileEntry>,
    file: Option<usize>,
    /// Preserved across a loading scope switch, when the new scope contains this path.
    preferred_path: Option<String>,
    pending_target: Option<FileTarget>,
    filter_query: String,
    filter_input: Option<Entity<Line>>,
    _filter_sub: Option<Subscription>,
    find_open: bool,
    find_query: String,
    find_input: Option<Entity<Line>>,
    _find_sub: Option<Subscription>,
    find_matches: Vec<usize>,
    find_at: usize,
    split_view: bool,
    ignore_whitespace: bool,
    full_file: HashSet<String>,
    patch: Patch,
    line: Option<usize>,
    thread: Option<usize>,
    pending_selected: Option<usize>,
    range: Option<usize>,
    range_mode: bool,
    draft: Option<Draft>,
    folded: HashSet<usize>,
    expanded: HashSet<String>,
    file_contents: HashMap<(String, String), Arc<Vec<String>>>,
    file_loading: Option<(String, String)>,
    file_error: Option<Note>,
    gap_expansions: HashMap<String, HashMap<usize, GapExpansion>>,
    file_list: ListState,
    patch_list: ListState,
    generation: u64,
    loading: bool,
    incomplete: Option<String>,
    files_error: Option<Note>,
    viewed: Option<HashMap<String, ViewedState>>,
    viewed_error: Option<Note>,
    writing: bool,
    write_error: Option<Note>,
    info_note: Option<Note>,
    _files: Option<Task<()>>,
    _file_fetch: Option<Task<()>>,
    _viewed: Option<Task<()>>,
    _write: Option<Task<()>>,
}

fn gone_note() -> Note {
    Note::error("GitHub is not connected")
}

async fn received<T>(reply: Reply<T>) -> Result<T, Note> {
    let Some(reply) = reply else { return Err(gone_note()) };
    match reply.await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => Err(Note::error(copy::sentence(&err.to_string()).into_owned())),
        Err(err) => Err(Note::error(format!("GitHub did not answer: {err}"))),
    }
}

impl Focusable for PrDiff {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle()
    }
}

impl PrDiff {
    pub(crate) fn new(
        service: impl Into<Arc<PrService>>,
        repo: Repo,
        detail: PrDetail,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut tile = Self::empty(service.into(), repo, detail, theme, cx);
        tile.load_files(cx);
        tile.load_viewed(cx);
        tile
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub(crate) fn is_same_pr(&self, repo: &Repo, number: u64) -> bool {
        self.repo.same_as(repo) && self.detail.summary.number == number
    }

    pub(crate) fn focus_target(&mut self, target: FileTarget, cx: &mut Context<Self>) {
        self.pending_target = Some(target);
        if self.scope != Scope::Whole {
            self.select_scope(Scope::Whole, cx);
            return;
        }
        if !self.loading && !self.files.is_empty() {
            self.apply_pending_target();
            cx.notify();
        }
    }

    fn apply_pending_target(&mut self) {
        let Some(target) = self.pending_target.take() else { return };
        let Some(file_idx) = self
            .files
            .iter()
            .position(|f| f.filename == target.path || f.previous_filename.as_deref() == Some(target.path.as_str()))
        else {
            return;
        };
        if !self.filter_query.is_empty() {
            self.filter_query.clear();
            self.rebuild_file_entries();
        }
        self.choose_file(Some(file_idx));
        self.area = Area::Patch;
        if let Some(line) = target.line {
            let side = target.side.unwrap_or(DiffSide::Right);
            if let Some(&(row, _)) = self
                .patch
                .lines
                .iter()
                .find(|(_, at)| side_line(*at, &side) == Some(line))
                .or_else(|| self.patch.lines.iter().find(|(_, at)| at.right == Some(line) || at.left == Some(line)))
            {
                self.select_line(row, None);
            }
        }
    }

    pub(crate) fn set_hints(&mut self, km: std::rc::Rc<mu_front::keymap::Keymap>, hints: bool, cx: &mut Context<Self>) {
        if !std::rc::Rc::ptr_eq(&self.km, &km) || self.hints != hints {
            self.km = km;
            self.hints = hints;
            cx.notify();
        }
    }

    fn empty(service: Arc<PrService>, repo: Repo, detail: PrDetail, t: Theme, cx: &mut Context<Self>) -> Self {
        let folded = detail
            .threads
            .iter()
            .enumerate()
            .filter_map(|(i, thread)| (thread.is_resolved || thread.is_outdated).then_some(i))
            .collect();
        let commit = detail.commits.len().saturating_sub(1);
        Self {
            service,
            repo,
            detail,
            t,
            folded,
            commit,
            focus: cx.focus_handle(),
            km: std::rc::Rc::new(crate::keys::defaults()),
            hints: true,
            pane: Pane::new("pr-diff", &cx.entity(), Self::draw, cx),
            area: Area::Files,
            scope: Scope::Whole,
            files: Vec::new(),
            file_entries: Vec::new(),
            file: None,
            preferred_path: None,
            pending_target: None,
            filter_query: String::new(),
            filter_input: None,
            _filter_sub: None,
            find_open: false,
            find_query: String::new(),
            find_input: None,
            _find_sub: None,
            find_matches: Vec::new(),
            find_at: 0,
            split_view: false,
            ignore_whitespace: false,
            full_file: HashSet::new(),
            patch: Patch::default(),
            line: None,
            thread: None,
            pending_selected: None,
            range: None,
            range_mode: false,
            draft: None,
            expanded: HashSet::new(),
            file_contents: HashMap::new(),
            file_loading: None,
            file_error: None,
            gap_expansions: HashMap::new(),
            file_list: ListState::new(0, ListAlignment::Top, px(0.)),
            patch_list: ListState::new(0, ListAlignment::Top, px(0.)),
            generation: 0,
            loading: false,
            incomplete: None,
            files_error: None,
            viewed: None,
            viewed_error: None,
            writing: false,
            write_error: None,
            info_note: None,
            _files: None,
            _file_fetch: None,
            _viewed: None,
            _write: None,
        }
    }

    fn scope_reason(&self, scope: Scope) -> Option<&'static str> {
        match scope {
            Scope::Commit if self.detail.commits.is_empty() => Some("No commits are available"),
            Scope::SinceReview if self.detail.last_review_commit.as_deref().is_none_or(str::is_empty) => {
                Some("No previous review commit is available")
            }
            Scope::SinceReview if self.detail.last_review_commit.as_ref() == Some(&self.detail.summary.head_sha) => {
                Some("There are no new commits since your last review")
            }
            _ => None,
        }
    }

    fn load_files(&mut self, cx: &mut Context<Self>) {
        let request = match self.scope {
            Scope::Whole => FileScope::Pull(self.detail.summary.number),
            Scope::Commit => FileScope::Commit(self.detail.commits[self.commit].sha.clone()),
            Scope::SinceReview => {
                let Some(base) = &self.detail.last_review_commit else { return };
                FileScope::Compare { base: base.clone(), head: self.detail.summary.head_sha.clone() }
            }
        };
        self.generation += 1;
        let generation = self.generation;
        if let Some(file) = self.selected_file() {
            self.preferred_path = Some(file.filename.clone());
        }
        self.files.clear();
        self.file_list.reset(0);
        self.choose_file(None);
        self.files_error = None;
        self.incomplete = None;
        self.loading = true;
        let reply = pr_act::files(&self.service, self.repo.clone(), request);
        self._files = Some(cx.spawn(async move |this, cx| {
            let result = received(reply).await;
            ux::gone::update(&this, cx, move |tile, cx| tile.files_loaded(generation, result, cx));
        }));
        cx.notify();
    }

    fn files_loaded(&mut self, generation: u64, result: Result<PrFiles, Note>, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        self.loading = false;
        match result {
            Ok(files) => self.install_files(files),
            Err(note) => self.files_error = Some(note),
        }
        cx.notify();
    }

    fn install_files(&mut self, PrFiles { mut files, truncated }: PrFiles) {
        let total = files.len();
        files.truncate(limits::PR_DIFF_FILES);
        self.incomplete = if total > files.len() {
            let qualifier = if truncated { " or more" } else { "" };
            Some(format!("Files shown: {} of {total}{qualifier}. Open the full list on GitHub.", files.len()))
        } else {
            truncated.then(|| "GitHub returned only part of the file list. Open the full list on GitHub.".into())
        };
        self.files = files;
        self.rebuild_file_entries();
        if self.pending_target.is_some() {
            self.apply_pending_target();
            return;
        }
        let matching = self.preferred_path.take().and_then(|path| self.files.iter().position(|f| f.filename == path));
        let first_visible = self.visible_file_indices().next();
        self.choose_file(matching.or(first_visible));
    }

    fn visible_file_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.file_entries.iter().filter_map(|e| match *e {
            FileEntry::File(i) => Some(i),
            FileEntry::Dir(_) => None,
        })
    }

    fn rebuild_file_entries(&mut self) {
        let needle = self.filter_query.trim().to_ascii_lowercase();
        let indices: Vec<usize> = self
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| needle.is_empty() || f.filename.to_ascii_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect();
        let has_dirs = indices.iter().any(|&i| self.files[i].filename.contains('/'));
        let mut entries = Vec::with_capacity(indices.len());
        let mut last_dir: Option<&str> = None;
        for i in indices {
            if has_dirs {
                let dir = self.files[i].filename.rsplit_once('/').map_or("", |(d, _)| d);
                if last_dir != Some(dir) {
                    if !dir.is_empty() {
                        entries.push(FileEntry::Dir(dir.to_string()));
                    }
                    last_dir = Some(dir);
                }
            }
            entries.push(FileEntry::File(i));
        }
        self.file_entries = entries;
        self.file_list.reset(self.file_entries.len());
    }

    fn entry_index_for_file(&self, file: usize) -> Option<usize> {
        self.file_entries.iter().position(|e| matches!(*e, FileEntry::File(i) if i == file))
    }

    fn ensure_filter_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Line> {
        if let Some(input) = &self.filter_input {
            return input.clone();
        }
        let input = cx.new(|cx| Line::new(&self.t, "Filter files (/)", &self.filter_query, window, cx));
        let sub = cx.subscribe_in(&input, window, |tile, _, ev: &LineEvent, window, cx| match ev {
            LineEvent::Changed(text) => {
                tile.filter_query = text.clone();
                tile.rebuild_file_entries();
                if let Some(cur) = tile.file
                    && tile.entry_index_for_file(cur).is_none()
                {
                    let first = tile.visible_file_indices().next();
                    tile.choose_file(first);
                }
                cx.notify();
            }
            LineEvent::Enter => {
                if tile.file.is_none() {
                    let first = tile.visible_file_indices().next();
                    tile.choose_file(first);
                }
                tile.area = Area::Patch;
                tile.focus.focus(window, cx);
                cx.notify();
            }
        });
        self.filter_input = Some(input.clone());
        self._filter_sub = Some(sub);
        input
    }

    fn ensure_find_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Line> {
        if let Some(input) = &self.find_input {
            return input.clone();
        }
        let input = cx.new(|cx| Line::new(&self.t, "Find in diff (Enter: next match)", &self.find_query, window, cx));
        let sub = cx.subscribe_in(&input, window, |tile, _, ev: &LineEvent, _, cx| match ev {
            LineEvent::Changed(text) => {
                tile.find_query = text.clone();
                tile.recompute_find_matches();
                if let Some(&row) = tile.find_matches.first() {
                    tile.find_at = 0;
                    tile.area = Area::Patch;
                    tile.select_line(row, None);
                }
                cx.notify();
            }
            LineEvent::Enter => {
                if !tile.find_matches.is_empty() {
                    tile.find_at = (tile.find_at + 1) % tile.find_matches.len();
                    let row = tile.find_matches[tile.find_at];
                    tile.area = Area::Patch;
                    tile.select_line(row, None);
                    cx.notify();
                }
            }
        });
        self.find_input = Some(input.clone());
        self._find_sub = Some(sub);
        input
    }

    fn recompute_find_matches(&mut self) {
        self.find_matches.clear();
        self.find_at = 0;
        let needle = self.find_query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return;
        }
        let Some(rows) = &self.patch.rows else { return };
        for i in 0..rows.len() {
            if let Some(text) = rows.code_text(i)
                && text.to_ascii_lowercase().contains(&needle)
            {
                self.find_matches.push(i);
            }
        }
    }

    fn visual_row_count(&self) -> usize {
        if self.split_view { self.patch.split_rows.len() } else { self.patch.row_count() }
    }

    fn visual_index_for_row(&self, row: usize) -> usize {
        if self.split_view {
            if row >= self.patch.row_count() {
                self.patch.split_rows.len() + (row - self.patch.row_count())
            } else {
                self.patch.split_rows.iter().position(|s| s.contains(row)).unwrap_or(0)
            }
        } else {
            row
        }
    }

    fn load_viewed(&mut self, cx: &mut Context<Self>) {
        self.viewed_error = None;
        let reply = pr_act::viewed_files(&self.service, self.repo.clone(), self.detail.summary.number);
        self._viewed = Some(cx.spawn(async move |this, cx| {
            let result = received(reply).await;
            ux::gone::update(&this, cx, move |tile, cx| {
                match result {
                    Ok(viewed) => tile.viewed = Some(viewed),
                    Err(note) => tile.viewed_error = Some(note),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn viewed_reason(&self) -> Option<&'static str> {
        if self.scope != Scope::Whole {
            Some("Viewed state is only available in Whole PR")
        } else if self.writing {
            Some("A GitHub write is in progress")
        } else if self.viewed_error.is_some() {
            Some("Could not load viewed state")
        } else if self.viewed.is_none() {
            Some("Loading viewed state…")
        } else if self.detail.id.is_empty() {
            Some("GitHub did not provide the pull request ID")
        } else if self.file.is_none() {
            Some("No file selected")
        } else {
            None
        }
    }

    fn is_viewed(&self, file: &PrFile) -> bool {
        self.viewed
            .as_ref()
            .and_then(|viewed| viewed.get(&file.filename))
            .is_some_and(|s| matches!(s, ViewedState::Viewed))
    }

    fn write_viewed(&mut self, cx: &mut Context<Self>) {
        if self.viewed_reason().is_some() {
            return;
        }
        let Some(file) = self.selected_file() else { return };
        let path = file.filename.clone();
        let viewed = !self.is_viewed(file);
        let generation = self.generation;
        let reply = pr_act::set_file_viewed(&self.service, self.detail.id.clone(), path.clone(), viewed);
        self.writing = true;
        self.write_error = None;
        self._write = Some(cx.spawn(async move |this, cx| {
            let result = received(reply).await;
            ux::gone::update(&this, cx, move |tile, cx| {
                tile.finish_write(path, viewed, generation, result);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn finish_write(&mut self, path: String, viewed: bool, generation: u64, result: Result<(), Note>) {
        self.writing = false;
        match result {
            Err(note) => self.write_error = Some(note),
            Ok(()) => {
                if let Some(states) = &mut self.viewed {
                    states.insert(path.clone(), if viewed { ViewedState::Viewed } else { ViewedState::Unviewed });
                }
                // The mutation is PR-wide; the auto-advance belongs only to the selection that asked for it.
                if viewed
                    && generation == self.generation
                    && let Some(i) = self.file
                    && self.files[i].filename == path
                {
                    let next = (i + 1..self.files.len()).chain(0..i).find(|&j| !self.is_viewed(&self.files[j]));
                    if let Some(next) = next {
                        self.choose_file(Some(next));
                    }
                }
            }
        }
    }

    fn selected_file(&self) -> Option<&PrFile> {
        self.file.and_then(|i| self.files.get(i))
    }

    fn current_ref(&self) -> String {
        match self.scope {
            Scope::Whole | Scope::SinceReview => self.detail.summary.head_sha.clone(),
            Scope::Commit => self
                .detail
                .commits
                .get(self.commit)
                .map_or_else(|| self.detail.summary.head_sha.clone(), |c| c.sha.clone()),
        }
    }

    fn is_loading_file(&self, path: &str) -> bool {
        let git_ref = self.current_ref();
        self.file_loading.as_ref().is_some_and(|(p, r)| p == path && r == &git_ref)
    }

    fn choose_file(&mut self, file: Option<usize>) {
        self.file = file;
        self.file_error = None;
        self.info_note = None;
        self.rebuild_patch();
        if let Some(i) = file
            && let Some(entry) = self.entry_index_for_file(i)
        {
            reveal(&self.file_list, entry);
        }
    }

    fn rebuild_patch(&mut self) {
        let git_ref = self.current_ref();
        let empty = HashMap::new();
        self.patch = self.selected_file().map_or_else(Patch::default, |file| {
            let file_lines = self.file_contents.get(&(file.filename.clone(), git_ref.clone())).map(|v| v.as_slice());
            let gap_exp = self.gap_expansions.get(&file.filename).unwrap_or(&empty);
            let mut patch = Patch::new(
                file,
                &self.detail.threads,
                self.expanded.contains(&file.filename),
                file_lines,
                gap_exp,
                self.ignore_whitespace,
                self.full_file.contains(&file.filename),
            );
            for (i, comment) in self.pending_comments().iter().enumerate().filter(|_| self.scope == Scope::Whole) {
                let a = &comment.anchor;
                if a.path != file.filename && file.previous_filename.as_ref() != Some(&a.path) {
                    continue;
                }
                match patch.lines.iter().find(|(_, at)| side_line(*at, &a.side) == Some(a.line as usize)) {
                    Some(&(row, _)) => patch.pending.entry(row).or_default().push(i),
                    None => patch.unplaced_pending.push(i),
                }
            }
            patch
        });
        self.patch_list.reset(self.visual_row_count() + self.patch.unplaced.len() + self.patch.unplaced_pending.len());
        self.line = self.patch.lines.first().map(|(row, _)| *row);
        self.thread = None;
        self.pending_selected = None;
        self.clear_range();
        self.recompute_find_matches();
    }

    fn load_full_file(&mut self, cx: &mut Context<Self>) {
        if self.draft.is_some() {
            return;
        }
        let Some(file) = self.selected_file() else { return };
        let path = file.filename.clone();
        let git_ref = self.current_ref();
        self.full_file.insert(path.clone());
        self.file_error = None;
        if self.file_contents.contains_key(&(path.clone(), git_ref.clone())) {
            self.rebuild_patch();
            cx.notify();
            return;
        }
        if self.file_loading.as_ref().is_some_and(|(p, r)| p == &path && r == &git_ref) {
            return;
        }
        self.file_loading = Some((path.clone(), git_ref.clone()));
        let reply = pr_act::file_contents(&self.service, self.repo.clone(), path.clone(), git_ref.clone());
        self._file_fetch = Some(cx.spawn(async move |this, cx| {
            let result = received(reply).await;
            ux::gone::update(&this, cx, move |tile, cx| {
                if tile.file_loading.as_ref().is_some_and(|(p, r)| p == &path && r == &git_ref) {
                    tile.file_loading = None;
                }
                match result {
                    Ok(text) => {
                        let lines: Vec<String> = text.lines().map(str::to_string).collect();
                        tile.file_contents.insert((path.clone(), git_ref.clone()), Arc::new(lines));
                        if tile.selected_file().is_some_and(|f| f.filename == path) && tile.current_ref() == git_ref {
                            tile.rebuild_patch();
                        }
                    }
                    Err(note) => {
                        tile.full_file.remove(&path);
                        tile.file_error = Some(note);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn step_file(&mut self, forward: bool) -> bool {
        let visible: Vec<usize> = self.visible_file_indices().collect();
        if visible.is_empty() {
            return false;
        }
        let pos = self.file.and_then(|cur| visible.iter().position(|&i| i == cur)).unwrap_or(0);
        let next = step(pos, visible.len(), forward);
        if self.file == Some(visible[next]) {
            return false;
        }
        self.choose_file(Some(visible[next]));
        true
    }

    fn copy_selected_lines(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(rows) = &self.patch.rows else { return false };
        let Some(line) = self.line else { return false };
        let (lo, hi) = match self.range {
            Some(start) => (start.min(line), start.max(line)),
            None => (line, line),
        };
        let collected: Vec<String> = (lo..=hi).filter_map(|r| rows.code_text(r)).collect();
        if collected.is_empty() {
            return false;
        }
        let count = collected.len();
        cx.write_to_clipboard(ClipboardItem::new_string(collected.join("\n")));
        self.info_note = Some(Note::info(format!("Copied {}", copy::count(count, "line", "lines"))));
        true
    }

    fn rebuild_patch_preserving_line(&mut self) {
        let old_addr = self.line.and_then(|row| self.patch.rows.as_ref()?.address(row));
        self.rebuild_patch();
        if let Some(addr) = old_addr
            && let Some(&(row, _)) = self.patch.lines.iter().find(|(_, at)| *at == addr)
        {
            self.select_line(row, None);
        }
    }

    fn expand_gap(&mut self, gap_id: usize, dir: ExpandDir, cx: &mut Context<Self>) {
        if self.draft.is_some() {
            return;
        }
        let Some(file) = self.selected_file() else { return };
        let path = file.filename.clone();
        let git_ref = self.current_ref();
        let prev_exp =
            self.gap_expansions.get(&path).and_then(|m| m.get(&gap_id)).copied().unwrap_or(GapExpansion::ZERO);
        {
            let entry = self.gap_expansions.entry(path.clone()).or_default().entry(gap_id).or_default();
            match dir {
                ExpandDir::Up => entry.from_bottom = entry.from_bottom.saturating_add(EXPAND_STEP),
                ExpandDir::Down => entry.from_top = entry.from_top.saturating_add(EXPAND_STEP),
                ExpandDir::All => {
                    entry.from_top = usize::MAX / 2;
                    entry.from_bottom = usize::MAX / 2;
                }
            }
        }
        self.file_error = None;
        if self.file_contents.contains_key(&(path.clone(), git_ref.clone())) {
            self.rebuild_patch_preserving_line();
            cx.notify();
            return;
        }
        if self.file_loading.as_ref().is_some_and(|(p, r)| p == &path && r == &git_ref) {
            return;
        }
        self.file_loading = Some((path.clone(), git_ref.clone()));
        let reply = pr_act::file_contents(&self.service, self.repo.clone(), path.clone(), git_ref.clone());
        self._file_fetch = Some(cx.spawn(async move |this, cx| {
            let result = received(reply).await;
            ux::gone::update(&this, cx, move |tile, cx| {
                if tile.file_loading.as_ref().is_some_and(|(p, r)| p == &path && r == &git_ref) {
                    tile.file_loading = None;
                }
                match result {
                    Ok(text) => {
                        let lines: Vec<String> = text.lines().map(str::to_string).collect();
                        tile.file_contents.insert((path.clone(), git_ref.clone()), Arc::new(lines));
                        if tile.selected_file().is_some_and(|f| f.filename == path) && tile.current_ref() == git_ref {
                            tile.rebuild_patch_preserving_line();
                        }
                    }
                    Err(note) => {
                        if let Some(map) = tile.gap_expansions.get_mut(&path) {
                            if prev_exp == GapExpansion::default() {
                                map.remove(&gap_id);
                            } else {
                                map.insert(gap_id, prev_exp);
                            }
                        }
                        tile.file_error = Some(note);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn select_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.scope != scope && self.scope_reason(scope).is_none() {
            self.scope = scope;
            self.expanded.clear();
            self.gap_expansions.clear();
            self.file_error = None;
            self.load_files(cx);
        }
    }

    fn step_commit(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.scope_reason(Scope::Commit).is_some() {
            return;
        }
        let next = if self.scope != Scope::Commit {
            self.commit
        } else {
            step(self.commit, self.detail.commits.len(), forward)
        };
        if self.scope != Scope::Commit || self.commit != next {
            self.scope = Scope::Commit;
            self.commit = next;
            self.expanded.clear();
            self.gap_expansions.clear();
            self.file_error = None;
            self.load_files(cx);
        }
    }

    fn select_line(&mut self, row: usize, thread: Option<usize>) {
        self.line = Some(row);
        self.thread = thread;
        self.pending_selected = None;
        reveal(&self.patch_list, self.visual_index_for_row(row));
    }

    fn move_cursor(&mut self, forward: bool) -> bool {
        match self.area {
            Area::Files => {
                if !self.step_file(forward) {
                    return false;
                }
            }
            Area::Patch => {
                let Some(i) = self.patch.lines.iter().position(|(row, _)| Some(*row) == self.line) else {
                    let Some(&(row, _)) = self.patch.lines.last() else { return false };
                    if forward {
                        return false;
                    }
                    self.select_line(row, None);
                    return true;
                };
                let next = step(i, self.patch.lines.len(), forward);
                if next == i {
                    return false;
                }
                self.select_line(self.patch.lines[next].0, None);
            }
        }
        true
    }

    fn jump_thread(&mut self, forward: bool) -> bool {
        let pending =
            self.patch.pending.iter().flat_map(|(&row, indices)| indices.iter().map(move |&i| (row, true, i)));
        let offset = self.patch.row_count() + self.patch.unplaced.len();
        let mut list = self
            .patch
            .threads
            .iter()
            .map(|&(row, i)| (row, false, i))
            .chain(pending)
            .chain(self.patch.unplaced_pending.iter().enumerate().map(|(row, &i)| (offset + row, true, i)))
            .collect::<Vec<_>>();
        list.sort_unstable();
        let Some(row) = self.line else {
            let entry = if forward { list.first() } else { list.last() };
            return entry.is_some_and(|&entry| self.select_thread_entry(entry));
        };
        let current = if let Some(i) = self.pending_selected {
            (row, true, i)
        } else if let Some(i) = self.thread {
            (row, false, i)
        } else if forward {
            (row, false, 0)
        } else {
            (row, true, usize::MAX)
        };
        let inclusive = self.pending_selected.is_none() && self.thread.is_none();
        let next = if forward {
            list.iter().find(|&&entry| entry > current || (inclusive && entry == current)).or(list.first())
        } else {
            list.iter().rev().find(|&&entry| entry < current).or(list.last())
        };
        next.is_some_and(|&entry| self.select_thread_entry(entry))
    }

    fn select_thread_entry(&mut self, (row, pending, i): (usize, bool, usize)) -> bool {
        self.area = Area::Patch;
        self.clear_range();
        self.select_line(row, (!pending).then_some(i));
        self.pending_selected = pending.then_some(i);
        true
    }

    fn toggle_thread(&mut self, thread: usize) {
        if !self.folded.remove(&thread) {
            self.folded.insert(thread);
        }
    }

    fn fold_selected(&mut self) -> bool {
        let Some(row) = self.line else { return false };
        let selected = self.selected_thread();
        let Some(thread) = selected else { return false };
        self.toggle_thread(thread);
        self.patch_list.remeasure_items(row..row + 1);
        reveal(&self.patch_list, row);
        true
    }

    fn expand_patch(&mut self) -> bool {
        if !self.patch.large {
            return false;
        }
        let Some(file) = self.selected_file() else { return false };
        self.expanded.insert(file.filename.clone());
        let old_line = self.line;
        self.rebuild_patch();
        if let Some(row) = old_line {
            self.select_line(row, None);
        }
        true
    }

    fn open_url(&self, cx: &App) {
        let pr = &self.detail.summary.url;
        let files = format!("{}/files", pr.trim_end_matches('/'));
        let url = if self.incomplete.is_some() || self.patch.limited {
            files.as_str()
        } else {
            self.selected_file().map(|file| file.blob_url.as_str()).filter(|url| !url.is_empty()).unwrap_or(&files)
        };
        cx.open_url(url);
    }

    pub(crate) fn action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(result) = self.review_action(action, window, cx) {
            if let Err(reason) = result {
                self.write_error = Some(reason.into());
            }
            cx.notify();
            return;
        }
        if self.draft.is_some() {
            return;
        }
        let changed = match action {
            Action::PrDiffUp | Action::PrDiffDown => {
                let forward = action == Action::PrDiffDown;
                if self.range_mode {
                    self.extend_range(forward).is_ok()
                } else {
                    let cleared = self.clear_range();
                    self.move_cursor(forward) || cleared
                }
            }
            Action::PrDiffFocus => {
                self.clear_range();
                self.area = if self.area == Area::Files { Area::Patch } else { Area::Files };
                true
            }
            Action::PrDiffSelect if self.files_error.is_some() => {
                self.load_files(cx);
                false
            }
            Action::PrDiffSelect if self.area == Area::Files => {
                self.area = Area::Patch;
                true
            }
            Action::PrDiffSelect => self.expand_patch() || self.fold_selected(),
            Action::PrDiffViewed if self.viewed_error.is_some() && self.scope == Scope::Whole => {
                self.load_viewed(cx);
                false
            }
            Action::PrDiffViewed => {
                self.write_viewed(cx);
                false
            }
            Action::PrDiffScope => {
                let next = Scope::ALL
                    .into_iter()
                    .cycle()
                    .skip_while(|s| *s != self.scope)
                    .skip(1)
                    .take(2)
                    .find(|&s| self.scope_reason(s).is_none());
                if let Some(next) = next {
                    self.select_scope(next, cx);
                }
                false
            }
            Action::PrDiffPrevCommit => {
                self.step_commit(false, cx);
                false
            }
            Action::PrDiffNextCommit => {
                self.step_commit(true, cx);
                false
            }
            Action::PrDiffNextThread => self.jump_thread(true),
            Action::PrDiffPrevThread => self.jump_thread(false),
            Action::PrDiffFold => self.fold_selected(),
            Action::PrDiffOpen => {
                self.open_url(cx);
                false
            }
            Action::PrDiffFilter => {
                let input = self.ensure_filter_input(window, cx);
                let handle = input.read(cx).focus_handle(cx);
                handle.focus(window, cx);
                true
            }
            Action::PrDiffFind => {
                self.find_open = true;
                let input = self.ensure_find_input(window, cx);
                let handle = input.read(cx).focus_handle(cx);
                handle.focus(window, cx);
                true
            }
            Action::PrDiffSplit => {
                self.split_view = !self.split_view;
                self.patch_list
                    .reset(self.visual_row_count() + self.patch.unplaced.len() + self.patch.unplaced_pending.len());
                if let Some(row) = self.line {
                    reveal(&self.patch_list, self.visual_index_for_row(row));
                }
                true
            }
            Action::PrDiffWhitespace => {
                self.ignore_whitespace = !self.ignore_whitespace;
                self.rebuild_patch_preserving_line();
                true
            }
            Action::PrDiffCopy => self.copy_selected_lines(cx),
            Action::PrDiffPrevFile => self.step_file(false),
            Action::PrDiffNextFile => self.step_file(true),
            _ => false,
        };
        if changed {
            cx.notify();
        }
    }
}

fn reveal(list: &ListState, row: usize) {
    if list.bounds_for_item(row).is_some() {
        list.scroll_to_reveal_item(row);
    } else {
        list.scroll_to(ListOffset { item_ix: row, offset_in_item: px(0.) });
    }
}

fn step(index: usize, len: usize, forward: bool) -> usize {
    if forward { (index + 1).min(len.saturating_sub(1)) } else { index.saturating_sub(1) }
}
