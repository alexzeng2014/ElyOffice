//! ElyBank's window: a library of papers, or one document.

use std::{
    io,
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ely_gpui_component::{
    buttons::Button,
    forms::{Choice, InputEvent, SearchInput, Select, Switch, TextInput},
    theme::{ActiveTheme as _, ControlSize},
};
use ely_lok::{LokView, Worker};
use ely_platform::AppId;
use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};

use crate::questions::{self, Analysis};
use crate::store::{
    db::Library,
    model::{Attachment, Document, Facets, Filter, Paper, QuestionBlock},
};

/// The window, with the document named on the command line.
pub fn open(app: AppId, window: &mut Window, cx: &mut App) -> Entity<ely_ui::Root> {
    ely_lok::init(cx);
    let Some(path) = launch_file() else {
        let bank = cx.new(|cx| Bank::new(window, cx));
        return ely_ui::root(app, Some(bank.into()), window, cx);
    };
    let view = match view(&path, None, Vec::new(), cx) {
        Ok(view) => view,
        Err(error) => ely_platform::startup::fail(app, &format!("{}: {error}", path.display())),
    };
    ely_ui::root(app, Some(view.into_any()), window, cx)
}

/// A read-only view of `path`.
fn view(
    path: &Path,
    window: Option<Range<usize>>,
    blocks: Vec<QuestionBlock>,
    cx: &mut App,
) -> io::Result<OpenView> {
    if is(path, "pdf") {
        let view = crate::pdf::PdfView::open(path, cx)?;
        view.update(cx, |view, _| view.set_page_window(window));
        return Ok(OpenView::Pdf(view));
    }
    let install = ely_lok::install_dir()?;
    let profile = ely_platform::data_dir(AppId::Bank)
        .map_err(|error| io::Error::other(format!("{error:#}")))?
        .join("lok-profile");
    std::fs::create_dir_all(&profile)?;
    let mut worker = Worker::spawn(&install, &profile)?;
    let doc = worker.load(&ely_lok::file_url(path))?;
    doc.set_read_only(&mut worker, true)?;
    let (feed, waiter) = (worker.feed(), worker.waiter());
    let shared = Arc::new(Mutex::new(worker));
    let mut guard = shared
        .lock()
        .map_err(|_| io::Error::other("the worker lock"))?;
    let laid = ely_lok::layout(&mut guard, &doc)?;
    drop(guard);
    let view = LokView::open(shared, doc, laid, (feed, waiter), cx);
    view.update(cx, |view, cx| view.set_page_window(window, cx));
    Ok(OpenView::Word(cx.new(|cx| WordView::new(view, blocks, cx))))
}

/// Whether `path`'s extension is `wanted`.
fn is(path: &Path, wanted: &str) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(wanted))
}

/// The document named on the command line, if one is.
fn launch_file() -> Option<PathBuf> {
    let path = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .find(|path| path.is_file() && ["docx", "doc", "pdf"].iter().any(|ext| is(path, ext)))?;
    std::fs::canonicalize(path).ok()
}

/// The filter value meaning no pick.
const ALL: &str = "__all__";

/// The library view.
pub struct Bank {
    libraries: Libraries,
    library: Option<Library>,
    papers: Vec<Paper>,
    selected: Option<usize>,
    detail: Vec<Document>,
    viewer: Option<Viewer>,
    segmenting: Option<Segmenting>,
    search: Entity<TextInput>,
    fields: Fields,
    facets: Facets,
    grade: Option<String>,
    subject: Option<String>,
    school_year: Option<String>,
    term: Option<String>,
    attachments: Vec<Attachment>,
    blocks: Vec<QuestionBlock>,
    block_selected: Option<String>,
    number_field: Entity<TextInput>,
    title_field: Entity<TextInput>,
    importing: bool,
    undo: Vec<Vec<QuestionBlock>>,
    redo: Vec<Vec<QuestionBlock>>,
    _search_sub: Subscription,
    error: Option<SharedString>,
}

/// The paper being edited.
struct Fields {
    title: Entity<TextInput>,
    grade: Entity<TextInput>,
    subject: Entity<TextInput>,
    exam_at: Entity<TextInput>,
    notes: Entity<TextInput>,
}

impl Bank {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (libraries, error) = match Libraries::load() {
            Ok(libraries) => (libraries, None),
            Err(error) => (Libraries::default(), Some(SharedString::from(error))),
        };
        let search = cx.new(|cx| TextInput::new(window, cx));
        let number_field = cx.new(|cx| TextInput::new(window, cx));
        let title_field = cx.new(|cx| TextInput::new(window, cx));
        let fields = Fields {
            title: cx.new(|cx| TextInput::new(window, cx)),
            grade: cx.new(|cx| TextInput::new(window, cx)),
            subject: cx.new(|cx| TextInput::new(window, cx)),
            exam_at: cx.new(|cx| TextInput::new(window, cx)),
            notes: cx.new(|cx| TextInput::new(window, cx)),
        };
        let search_sub = cx.subscribe(&search, |bank, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Changed | InputEvent::Submit) {
                bank.refresh(cx);
            }
        });
        let mut bank = Self {
            libraries,
            library: None,
            papers: Vec::new(),
            selected: None,
            detail: Vec::new(),
            viewer: None,
            segmenting: None,
            search,
            fields,
            facets: Facets::default(),
            grade: None,
            subject: None,
            school_year: None,
            term: None,
            attachments: Vec::new(),
            blocks: Vec::new(),
            block_selected: None,
            number_field,
            title_field,
            importing: false,
            undo: Vec::new(),
            redo: Vec::new(),
            _search_sub: search_sub,
            error,
        };
        if let Some(last) = bank.libraries.last.clone() {
            bank.open(PathBuf::from(last), cx);
        }
        bank
    }

    /// Opens the library at `root`, creating it if it is new.
    fn open(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        match Library::open(&root) {
            Ok(library) => {
                self.library = Some(library);
                self.selected = None;
                self.detail.clear();
                self.blocks.clear();
                self.block_selected = None;
                self.refresh_facets(cx);
                self.refresh(cx);
                if self.selected.is_none() && !self.papers.is_empty() {
                    self.select(0, cx);
                }
                self.libraries.remember(&root);
                if let Err(error) = self.libraries.save() {
                    self.error = Some(SharedString::from(format!(
                        "the library list did not save: {error}"
                    )));
                }
            }
            Err(error) => {
                self.error =
                    Some(self.text(cx, "bank.error.open", &[("error", &error.to_string())]));
            }
        }
        cx.notify();
    }

    fn pick(&mut self, cx: &mut Context<Self>) {
        let start = self
            .library
            .as_ref()
            .map(|library| library.root().to_path_buf());
        let mut dialog = rfd::FileDialog::new();
        if let Some(start) = start {
            dialog = dialog.set_directory(start);
        }
        let Some(folder) = dialog.pick_folder() else {
            return;
        };
        self.open(folder, cx);
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        if self.importing {
            return;
        }
        let Some(library) = self.library.as_ref() else {
            return;
        };
        let root = library.root().to_path_buf();
        let Some(files) = rfd::FileDialog::new().pick_files() else {
            return;
        };
        let profile = match ely_platform::data_dir(AppId::Bank) {
            Ok(dir) => dir.join("lok-profile"),
            Err(error) => {
                return self.fail(io::Error::other(format!("{error:#}")), cx);
            }
        };
        if let Err(error) = std::fs::create_dir_all(&profile) {
            return self.fail(error, cx);
        }
        self.importing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    let mut library = Library::open(&root)?;
                    Ok::<_, io::Error>(crate::import::files(&mut library, &files, &profile))
                })
                .await;
            this.update(cx, |bank, cx| bank.imported(done, cx)).ok();
        })
        .detach();
    }

    fn imported(&mut self, done: io::Result<Vec<String>>, cx: &mut Context<Self>) {
        self.importing = false;
        match done {
            Ok(errors) => {
                self.selected = None;
                self.detail.clear();
                self.blocks.clear();
                self.block_selected = None;
                self.refresh_facets(cx);
                self.refresh(cx);
                if !errors.is_empty() {
                    self.error = Some(SharedString::from(errors.join("; ")));
                }
            }
            Err(error) => self.fail(error, cx),
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.library = None;
        self.papers.clear();
        self.selected = None;
        self.detail.clear();
        self.blocks.clear();
        self.undo.clear();
        self.redo.clear();
        cx.notify();
    }

    fn open_document(&mut self, id: String, cx: &mut Context<Self>) {
        let opened = match (
            self.library.as_ref(),
            self.papers.get(self.selected.unwrap_or(0)),
        ) {
            (Some(library), Some(paper)) => library.document(&id).and_then(|document| {
                let document = document.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "the document is gone")
                })?;
                let segments = library.segments(&paper.id)?;
                let window = segments
                    .iter()
                    .find(|segment| segment.document_id == document.id)
                    .map(|segment| {
                        (segment.start_page.max(1) as usize - 1)..segment.end_page.max(1) as usize
                    });
                let path = library.root().join(&document.blob_path);
                let blocks = library
                    .blocks(&paper.id)?
                    .into_iter()
                    .filter(|block| block.document_id == document.id)
                    .collect();
                view(&path, window, blocks, cx).map(|view| Viewer {
                    name: document.original_name,
                    view,
                })
            }),
            _ => Err(io::Error::other("no paper is selected")),
        };
        match opened {
            Ok(viewer) => self.viewer = Some(viewer),
            Err(error) => self.fail(error, cx),
        }
        cx.notify();
    }

    /// Reads the selected paper's numbering and shows the mapping card.
    fn start_segment(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(paper) = self.papers.get(index).cloned() else {
            return;
        };
        let Some(library) = self.library.as_ref() else {
            return;
        };
        let segments = match library.segments(&paper.id) {
            Ok(segments) => segments,
            Err(error) => return self.fail(error, cx),
        };
        let Some(segment) = segments
            .iter()
            .find(|segment| segment.kind == "paper")
            .cloned()
        else {
            self.error = Some(self.text(cx, "bank.segment.none", &[]));
            return cx.notify();
        };
        let documents = match library.documents(&paper.id) {
            Ok(documents) => documents,
            Err(error) => return self.fail(error, cx),
        };
        let Some(document) = documents
            .iter()
            .find(|document| document.id == segment.document_id)
            .cloned()
        else {
            self.error = Some(self.text(cx, "bank.segment.none", &[]));
            return cx.notify();
        };
        let docx = library.root().join(&document.blob_path);
        let (mut analysis, pages) = match document.engine.as_str() {
            "mupdf" => match questions::pdf::analyze(&docx) {
                Ok((analysis, pages)) => (analysis, Some(pages)),
                Err(error) => return self.fail(error, cx),
            },
            _ => match questions::analyze(&docx) {
                Ok(analysis) => (analysis, None),
                Err(error) => return self.fail(error, cx),
            },
        };
        if analysis.candidates.is_empty() {
            self.error = Some(self.text(cx, "bank.segment.none", &[]));
            return cx.notify();
        }
        let profile = library.profiles().ok().and_then(|profiles| {
            profiles
                .into_iter()
                .find(|profile| profile.signature == analysis.signature)
        });
        if let Some(profile) = profile
            && let Ok(mapping) = serde_json::from_str(&profile.mapping_json)
        {
            analysis.mapping = mapping;
        }
        let target_depth = analysis.mapping.target_depth.clamp(1, 3);
        self.segmenting = Some(Segmenting {
            paper_id: paper.id,
            title: paper.title,
            document_id: document.id,
            segment_id: segment.id,
            start_page: segment.start_page,
            end_page: segment.end_page,
            engine: document.engine,
            docx,
            analysis,
            target_depth,
            save_profile: false,
            busy: false,
            pages,
        });
        cx.notify();
    }

    /// Finds the questions and stores the proposed blocks.
    fn run_segment(&mut self, cx: &mut Context<Self>) {
        let Some(segmenting) = self.segmenting.as_mut() else {
            return;
        };
        if segmenting.busy {
            return;
        }
        segmenting.busy = true;
        segmenting.analysis.mapping.target_depth = segmenting.target_depth;
        if segmenting.engine == "mupdf"
            && let Some(pages) = segmenting.pages.take()
        {
            let analysis = segmenting.analysis.clone();
            return self.finish_segment(Ok((analysis, pages)), cx);
        }
        let analysis = segmenting.analysis.clone();
        let docx = segmenting.docx.clone();
        let profile = match ely_platform::data_dir(AppId::Bank) {
            Ok(dir) => dir.join("lok-profile"),
            Err(error) => {
                return self.fail(io::Error::other(format!("{error:#}")), cx);
            }
        };
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    let mut analysis = analysis;
                    let rects = questions::locate_all(&mut analysis, &docx, &profile)?;
                    Ok::<_, io::Error>((analysis, questions::pages(&rects)))
                })
                .await;
            this.update(cx, |bank, cx| bank.finish_segment(done, cx))
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn finish_segment(
        &mut self,
        done: io::Result<(Analysis, Vec<crate::questions::blocks::Page>)>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut segmenting) = self.segmenting.take() else {
            return;
        };
        let (analysis, pages) = match done {
            Ok(done) => done,
            Err(error) => {
                segmenting.busy = false;
                self.segmenting = Some(segmenting);
                return self.fail(error, cx);
            }
        };
        let blocks = questions::make_blocks(
            &analysis,
            &pages,
            segmenting.start_page,
            segmenting.end_page,
        );
        if blocks.is_empty() {
            segmenting.busy = false;
            self.segmenting = Some(segmenting);
            self.error = Some(self.text(cx, "bank.segment.none", &[]));
            return cx.notify();
        }
        let result = {
            let Some(library) = self.library.as_mut() else {
                return;
            };
            library
                .replace_blocks(
                    &segmenting.paper_id,
                    &segmenting.document_id,
                    &segmenting.segment_id,
                    &blocks,
                )
                .and_then(|_| library.set_segmentation(&segmenting.paper_id, "proposed"))
                .and_then(|()| match segmenting.save_profile {
                    true => match library.profile_for(&analysis.signature) {
                        Ok(Some(_)) => Ok(()),
                        _ => {
                            let mapping =
                                serde_json::to_string(&analysis.mapping).unwrap_or_default();
                            library
                                .save_profile(
                                    &segmenting.title,
                                    &analysis.signature,
                                    &mapping,
                                    analysis.mapping.target_depth,
                                )
                                .map(|_| ())
                        }
                    },
                    false => Ok(()),
                })
        };
        match result {
            Ok(()) => {
                log::info!("bank: {} blocks proposed", blocks.len());
                self.refresh(cx);
            }
            Err(error) => self.fail(error, cx),
        }
    }

    /// Writes the metadata fields to the selected paper.
    fn save_meta(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(paper) = self.papers.get(index).cloned() else {
            return;
        };
        let title = self.fields.title.read(cx).text().trim().to_string();
        if title.is_empty() {
            self.error = Some(self.text(cx, "bank.error.title", &[]));
            return cx.notify();
        }
        let mut updated = paper.clone();
        updated.title = title;
        updated.grade = optional(self.fields.grade.read(cx).text());
        updated.subject = optional(self.fields.subject.read(cx).text());
        updated.exam_at = optional(self.fields.exam_at.read(cx).text());
        updated.notes = self.fields.notes.read(cx).text().trim().to_string();
        let written = match self.library.as_mut() {
            Some(library) => library.update_paper(&updated),
            None => return,
        };
        match written {
            Ok(()) => {
                self.error = None;
                self.refresh_facets(cx);
                self.refresh(cx);
                self.selected = self.papers.iter().position(|paper| paper.id == updated.id);
                if let Some(index) = self.selected {
                    self.load_detail(index, cx);
                }
            }
            Err(error) => self.fail(error, cx),
        }
        cx.notify();
    }

    /// The fields, files and blocks of paper `index`.
    fn load_detail(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(paper) = self.papers.get(index) else {
            self.detail.clear();
            return;
        };
        self.fields
            .title
            .update(cx, |input, cx| input.set_text(paper.title.clone(), cx));
        self.fields.grade.update(cx, |input, cx| {
            input.set_text(paper.grade.clone().unwrap_or_default(), cx);
        });
        self.fields.subject.update(cx, |input, cx| {
            input.set_text(paper.subject.clone().unwrap_or_default(), cx);
        });
        self.fields.exam_at.update(cx, |input, cx| {
            input.set_text(paper.exam_at.clone().unwrap_or_default(), cx);
        });
        self.fields
            .notes
            .update(cx, |input, cx| input.set_text(paper.notes.clone(), cx));
        let documents = match self.library.as_ref() {
            Some(library) => library.documents(&paper.id),
            None => Ok(Vec::new()),
        };
        self.detail = match documents {
            Ok(documents) => documents,
            Err(error) => {
                self.error =
                    Some(self.text(cx, "bank.error.open", &[("error", &error.to_string())]));
                Vec::new()
            }
        };
        let attachments = match self.library.as_ref() {
            Some(library) => library.attachments(&paper.id),
            None => Ok(Vec::new()),
        };
        self.attachments = match attachments {
            Ok(attachments) => attachments,
            Err(error) => {
                self.error =
                    Some(self.text(cx, "bank.error.open", &[("error", &error.to_string())]));
                Vec::new()
            }
        };
        let blocks = match self.library.as_ref() {
            Some(library) => library.blocks(&paper.id),
            None => Ok(Vec::new()),
        };
        self.blocks = match blocks {
            Ok(blocks) => blocks,
            Err(error) => {
                self.error =
                    Some(self.text(cx, "bank.error.open", &[("error", &error.to_string())]));
                Vec::new()
            }
        };
    }

    /// Confirms every proposed block of the selected paper.
    fn confirm_all(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(paper) = self.papers.get(index).cloned() else {
            return;
        };
        let result = match self.library.as_mut() {
            Some(library) => library.confirm_blocks(&paper.id),
            None => return,
        };
        match result {
            Ok(count) => {
                log::info!("bank: {count} blocks confirmed");
                self.load_detail(index, cx);
                self.refresh(cx);
            }
            Err(error) => self.fail(error, cx),
        }
    }

    fn select_block(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(block) = self.blocks.iter().find(|block| block.id == id).cloned() else {
            return;
        };
        self.number_field.update(cx, |input, cx| {
            input.set_text(block.number.clone().unwrap_or_default(), cx);
        });
        self.title_field.update(cx, |input, cx| {
            input.set_text(block.title.clone().unwrap_or_default(), cx);
        });
        self.block_selected = Some(id);
        cx.notify();
    }

    /// Writes the selected block's number and title.
    fn save_block(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.block_selected.clone() else {
            return;
        };
        let Some(index) = self.selected else {
            return;
        };
        let Some(block) = self.blocks.iter().find(|block| block.id == id).cloned() else {
            return;
        };
        let number = self.number_field.read(cx).text().trim().to_string();
        let title = self.title_field.read(cx).text().trim().to_string();
        let mut changed = block;
        changed.number = (!number.is_empty()).then_some(number);
        changed.title = (!title.is_empty()).then_some(title);
        let result = match self.library.as_mut() {
            Some(library) => library.update_block(&changed),
            None => return,
        };
        match result {
            Ok(()) => {
                self.load_detail(index, cx);
                self.refresh(cx);
            }
            Err(error) => self.fail(error, cx),
        }
    }

    /// Writes the paper's originals and a manifest into a zip.
    fn export_paper(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(paper) = self.papers.get(index).cloned() else {
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("{}.zip", paper.title))
            .save_file()
        else {
            return;
        };
        let result = match self.library.as_ref() {
            Some(library) => export(library, &paper, &path),
            None => return,
        };
        if let Err(error) = result {
            self.fail(error, cx);
        }
    }

    /// Keeps the blocks as they are, before an edit.
    fn snapshot(&mut self) {
        self.undo.push(self.blocks.clone());
        self.redo.clear();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        let Some(previous) = self.undo.pop() else {
            return;
        };
        let current = self.blocks.clone();
        if self.restore(&previous, cx).is_ok() {
            self.redo.push(current);
        } else {
            self.undo.push(previous);
        }
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        let Some(next) = self.redo.pop() else {
            return;
        };
        let current = self.blocks.clone();
        if self.restore(&next, cx).is_ok() {
            self.undo.push(current);
        } else {
            self.redo.push(next);
        }
    }

    fn restore(&mut self, blocks: &[QuestionBlock], cx: &mut Context<Self>) -> io::Result<()> {
        let Some(index) = self.selected else {
            return Ok(());
        };
        let Some(paper) = self.papers.get(index) else {
            return Ok(());
        };
        let paper_id = paper.id.clone();
        let library = self
            .library
            .as_mut()
            .ok_or_else(|| io::Error::other("no library"))?;
        library.restore_blocks(&paper_id, blocks)?;
        self.load_detail(index, cx);
        cx.notify();
        Ok(())
    }

    /// Confirms, deletes, re-levels, splits or merges one block.
    fn block_action(&mut self, id: String, action: u8, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(block) = self.blocks.iter().find(|block| block.id == id).cloned() else {
            return;
        };
        if action >= 4 {
            match action {
                4 => self.split_block(id, cx),
                _ => self.merge_block(id, cx),
            }
            return;
        }
        self.snapshot();
        let result = {
            let Some(library) = self.library.as_mut() else {
                return;
            };
            match action {
                0 => library.confirm_block(&id),
                1 => library.delete_block(&id),
                2 | 3 => {
                    let level = match action {
                        2 => block.level.saturating_sub(1).max(1),
                        _ => (block.level + 1).min(3),
                    };
                    let parent = match level {
                        1 => None,
                        2 => self
                            .blocks
                            .iter()
                            .rev()
                            .find(|other| other.level == 1 && other.sort_order < block.sort_order)
                            .map(|other| other.id.clone()),
                        _ => self
                            .blocks
                            .iter()
                            .rev()
                            .find(|other| other.level == 2 && other.sort_order < block.sort_order)
                            .map(|other| other.id.clone()),
                    };
                    let mut changed = block.clone();
                    changed.level = level;
                    changed.parent_id = parent;
                    library.update_block(&changed)
                }
                _ => Ok(()),
            }
        };
        match result {
            Ok(()) => {
                self.load_detail(index, cx);
                self.refresh(cx);
            }
            Err(error) => self.fail(error, cx),
        }
    }

    /// Splits a block in two at its middle.
    fn split_block(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(paper_index) = self.selected else {
            return;
        };
        let Some(at) = self.blocks.iter().position(|block| block.id == id) else {
            return;
        };
        let block = self.blocks[at].clone();
        let Ok(mut bbox) = serde_json::from_str::<BlockBox>(&block.bbox_json) else {
            return;
        };
        let Some((first_pages, second)) = split_pages(&bbox.pages) else {
            return;
        };
        bbox.pages = first_pages;
        self.snapshot();
        let first_box = serde_json::to_string(&bbox).unwrap_or_default();
        let second_box = serde_json::to_string(&BlockBox {
            column: 0,
            pages: second.clone(),
        })
        .unwrap_or_default();
        let mut list = self.blocks.clone();
        let first = &mut list[at];
        first.end_page = bbox.pages.last().map_or(first.end_page, |page| page.page);
        first.bbox_json = first_box;
        let mut next = block.clone();
        next.id = uuid::Uuid::new_v4().to_string();
        next.start_page = second[0].page;
        next.end_page = second.last().map_or(next.start_page, |page| page.page);
        next.bbox_json = second_box;
        next.number = block.number.as_ref().map(|number| format!("{number}-2"));
        next.revision = 0;
        next.status = "proposed".into();
        next.edited_after_confirm = false;
        next.confirmed_revision = None;
        list.insert(at + 1, next);
        for (order, block) in list.iter_mut().enumerate() {
            block.sort_order = order as i64;
        }
        let result = match self.library.as_mut() {
            Some(library) => library.restore_blocks(&self.papers[paper_index].id, &list),
            None => return,
        };
        match result {
            Ok(()) => {
                self.load_detail(paper_index, cx);
                self.refresh(cx);
            }
            Err(error) => self.fail(error, cx),
        }
    }

    /// Merges a block with the next one of its level.
    fn merge_block(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(at) = self.blocks.iter().position(|block| block.id == id) else {
            return;
        };
        let Some(next) = self.blocks.get(at + 1).cloned() else {
            return;
        };
        if next.level != self.blocks[at].level
            || next.parent_id != self.blocks[at].parent_id
            || self
                .blocks
                .iter()
                .any(|block| block.parent_id.as_deref() == Some(next.id.as_str()))
        {
            return;
        }
        let Ok(mut first) = serde_json::from_str::<BlockBox>(&self.blocks[at].bbox_json) else {
            return;
        };
        let Ok(second) = serde_json::from_str::<BlockBox>(&next.bbox_json) else {
            return;
        };
        merge_pages(&mut first.pages, second.pages);
        self.snapshot();
        let mut list = self.blocks.clone();
        list[at].end_page = next.end_page;
        list[at].bbox_json = serde_json::to_string(&first).unwrap_or_default();
        list.remove(at + 1);
        for (order, block) in list.iter_mut().enumerate() {
            block.sort_order = order as i64;
        }
        let result = match self.library.as_mut() {
            Some(library) => library.restore_blocks(&self.papers[index].id, &list),
            None => return,
        };
        match result {
            Ok(()) => {
                self.load_detail(index, cx);
                self.refresh(cx);
            }
            Err(error) => self.fail(error, cx),
        }
    }

    fn fail(&mut self, error: io::Error, cx: &mut Context<Self>) {
        self.error = Some(self.text(cx, "bank.error.open", &[("error", &error.to_string())]));
        cx.notify();
    }

    /// Sets one filter; `field` numbers grade, subject, year, term.
    fn set_facet(&mut self, field: usize, value: Option<String>, cx: &mut Context<Self>) {
        match field {
            0 => self.grade = value,
            1 => self.subject = value,
            2 => self.school_year = value,
            3 => self.term = value,
            _ => return,
        }
        self.refresh(cx);
    }

    /// The filter values, and forgetting picks the library no longer has.
    fn refresh_facets(&mut self, cx: &mut Context<Self>) {
        let facets = match self.library.as_ref() {
            Some(library) => library.facets(),
            None => Ok(Facets::default()),
        };
        match facets {
            Ok(facets) => {
                if self
                    .grade
                    .as_ref()
                    .is_some_and(|v| !facets.grades.contains(v))
                {
                    self.grade = None;
                }
                if self
                    .subject
                    .as_ref()
                    .is_some_and(|v| !facets.subjects.contains(v))
                {
                    self.subject = None;
                }
                if self
                    .school_year
                    .as_ref()
                    .is_some_and(|v| !facets.school_years.contains(v))
                {
                    self.school_year = None;
                }
                if self
                    .term
                    .as_ref()
                    .is_some_and(|v| !facets.terms.contains(v))
                {
                    self.term = None;
                }
                self.facets = facets;
            }
            Err(error) => self.fail(error, cx),
        }
    }

    /// The papers matching the search field and filters.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let selected = self
            .selected
            .and_then(|index| self.papers.get(index))
            .map(|paper| paper.id.clone());
        let query = self.search.read(cx).text().trim().to_string();
        let filter = Filter {
            query: (!query.is_empty()).then_some(query),
            grade: self.grade.clone(),
            subject: self.subject.clone(),
            school_year: self.school_year.clone(),
            term: self.term.clone(),
            ..Filter::default()
        };
        let papers = match self.library.as_ref() {
            Some(library) => library.papers(&filter),
            None => Ok(Vec::new()),
        };
        let shown = match papers {
            Ok(papers) => papers,
            Err(error) => {
                self.fail(error, cx);
                Vec::new()
            }
        };
        let kept = selected.and_then(|id| shown.iter().position(|paper| paper.id == id));
        if kept.is_none() {
            self.detail.clear();
        }
        self.papers = shown;
        self.selected = kept;
        cx.notify();
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = Some(index);
        self.load_detail(index, cx);
        cx.notify();
    }

    fn text(&self, cx: &App, key: &str, args: &[(&str, &str)]) -> SharedString {
        ely_ui::i18n::text(cx, key, args)
    }
}

impl Bank {
    /// The mapping card: each style's level and where cutting stops.
    fn segment_card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(segmenting) = self.segmenting.take() else {
            return div().into_any_element();
        };
        let this = cx.entity();
        let (styles, depth, start, save, ignore) = (
            self.text(cx, "bank.segment.styles", &[]),
            self.text(cx, "bank.segment.depth", &[]),
            self.text(cx, "bank.segment.start", &[]),
            self.text(cx, "bank.segment.save", &[]),
            self.text(cx, "bank.segment.ignore", &[]),
        );
        let mut rows = Vec::new();
        for (index, stat) in segmenting.analysis.stats.iter().enumerate() {
            let key = stat.key.clone();
            let current = segmenting
                .analysis
                .mapping
                .levels
                .get(&key)
                .copied()
                .unwrap_or(0);
            let choices = vec![
                Choice::new("0", ignore.clone()),
                Choice::new("1", "1"),
                Choice::new("2", "2"),
                Choice::new("3", "3"),
            ];
            let this = this.clone();
            let select = Select::new(("bank-level", index), choices)
                .selected(current.to_string())
                .size(ControlSize::Sm)
                .on_change(move |value, _, cx| {
                    let level: u8 = value.parse().unwrap_or(0);
                    this.update(cx, |bank, cx| {
                        if let Some(segmenting) = bank.segmenting.as_mut() {
                            if level == 0 {
                                segmenting.analysis.mapping.levels.remove(&key);
                            } else {
                                segmenting
                                    .analysis
                                    .mapping
                                    .levels
                                    .insert(key.clone(), level);
                            }
                            cx.notify();
                        }
                    });
                });
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(div().text_sm().child(format!(
                        "{} · {} · {} · {:.0} pt",
                        stat.key, stat.count, stat.indent, stat.size_pt
                    )))
                    .child(select)
                    .into_any_element(),
            );
        }
        let depth_choices = (1..=3)
            .map(|level| Choice::new(level.to_string(), level.to_string()))
            .collect::<Vec<_>>();
        let this = cx.entity();
        let depth_select = Select::new("bank-depth", depth_choices)
            .selected(segmenting.target_depth.to_string())
            .size(ControlSize::Sm)
            .on_change(move |value, _, cx| {
                let level: u8 = value.parse().unwrap_or(2);
                this.update(cx, |bank, cx| {
                    if let Some(segmenting) = bank.segmenting.as_mut() {
                        segmenting.target_depth = level;
                    }
                    cx.notify();
                });
            });
        let this = cx.entity();
        let save_switch = Switch::new("bank-save-profile", segmenting.save_profile)
            .label(save.clone())
            .on_change(move |on, _, cx| {
                this.update(cx, |bank, cx| {
                    if let Some(segmenting) = bank.segmenting.as_mut() {
                        segmenting.save_profile = on;
                    }
                    cx.notify();
                });
            });
        let this = cx.entity();
        let start = Button::new("bank-segment-start", start)
            .disabled(segmenting.busy)
            .on_click(move |_, _, cx| {
                this.update(cx, |bank, cx| bank.run_segment(cx));
            });
        let this = cx.entity();
        let cancel = Button::new(
            "bank-segment-cancel",
            ely_ui::i18n::text(cx, "dialog.cancel", &[]),
        )
        .on_click(move |_, _, cx| {
            this.update(cx, |bank, cx| {
                bank.segmenting = None;
                cx.notify();
            });
        });
        let card = div()
            .flex()
            .flex_col()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().colors.border)
            .p_4()
            .child(div().text_lg().child(styles))
            .children(rows)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().text_sm().child(depth))
                    .child(depth_select),
            )
            .child(save_switch)
            .child(div().flex().gap_2().child(start).child(cancel))
            .into_any_element();
        self.segmenting = Some(segmenting);
        card
    }
}

impl Render for Bank {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.segmenting.is_some() {
            let bg = cx.theme().colors.bg;
            let card = self.segment_card(cx);
            return div()
                .size_full()
                .p(px(24.0))
                .flex()
                .flex_col()
                .gap_3()
                .bg(bg)
                .child(card)
                .into_any_element();
        }
        let theme = cx.theme();
        let (fg, muted, surface, border) = (
            theme.colors.fg,
            theme.colors.fg_muted,
            theme.colors.surface,
            theme.colors.border,
        );
        let this = cx.entity();
        if let Some(viewer) = &self.viewer {
            let back = {
                let this = this.clone();
                Button::new("bank-back", self.text(cx, "bank.back", &[])).on_click(
                    move |_, _, cx| {
                        this.update(cx, |bank, cx| {
                            bank.viewer = None;
                            cx.notify();
                        });
                    },
                )
            };
            let copy = {
                let this = this.clone();
                Button::new("bank-copy", self.text(cx, "bank.copy", &[])).on_click(
                    move |_, _, cx| {
                        this.update(cx, |bank, cx| {
                            if let Some(viewer) = &bank.viewer {
                                viewer.view.copy(cx);
                            }
                        });
                    },
                )
            };
            let copy_text = {
                let this = this.clone();
                Button::new("bank-copy-text", self.text(cx, "bank.copy.text", &[])).on_click(
                    move |_, _, cx| {
                        this.update(cx, |bank, cx| {
                            if let Some(viewer) = &bank.viewer {
                                viewer.view.copy_text(cx);
                            }
                        });
                    },
                )
            };
            let copy_image = {
                let this = this.clone();
                Button::new("bank-copy-image", self.text(cx, "bank.copy.image", &[])).on_click(
                    move |_, _, cx| {
                        this.update(cx, |bank, cx| {
                            if let Some(viewer) = &bank.viewer {
                                viewer.view.copy_image(cx);
                            }
                        });
                    },
                )
            };
            return div()
                .size_full()
                .flex()
                .flex_col()
                .gap_2()
                .bg(theme.colors.bg)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px(px(8.0))
                        .child(back)
                        .child(copy)
                        .child(copy_text)
                        .child(copy_image)
                        .child(div().text_sm().text_color(muted).child(viewer.name.clone())),
                )
                .child(viewer.view.element())
                .into_any_element();
        }
        let open = {
            let this = this.clone();
            Button::new("bank-open", self.text(cx, "bank.library.open", &[])).on_click(
                move |_, _, cx| {
                    this.update(cx, |bank, cx| bank.pick(cx));
                },
            )
        };
        let body: AnyElement = match self.library.as_ref() {
            None => {
                let recent: Vec<AnyElement> = self
                    .libraries
                    .recent
                    .iter()
                    .map(|root| {
                        let root = root.clone();
                        let clicked = root.clone();
                        let this = this.clone();
                        div()
                            .id(SharedString::from(format!("bank-recent-{root}")))
                            .cursor_pointer()
                            .rounded_md()
                            .px_3()
                            .py_2()
                            .hover(|style| style.bg(theme.colors.hover))
                            .on_click(move |_, _, cx| {
                                let root = PathBuf::from(clicked.clone());
                                this.update(cx, |bank, cx| bank.open(root, cx));
                            })
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(fg)
                                    .child(SharedString::from(root)),
                            )
                            .into_any_element()
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(div().text_lg().text_color(fg).child(self.text(
                        cx,
                        "bank.library.none",
                        &[],
                    )))
                    .child(open)
                    .when(!recent.is_empty(), |panel| {
                        panel.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_sm().text_color(muted).child(self.text(
                                    cx,
                                    "bank.library.recent",
                                    &[],
                                )))
                                .children(recent),
                        )
                    })
                    .into_any_element()
            }
            Some(library) => {
                let close = {
                    let this = this.clone();
                    Button::new("bank-close", self.text(cx, "bank.library.close", &[])).on_click(
                        move |_, _, cx| {
                            this.update(cx, |bank, cx| bank.close(cx));
                        },
                    )
                };
                let import = {
                    let this = this.clone();
                    Button::new("bank-import", self.text(cx, "bank.import", &[])).on_click(
                        move |_, _, cx| {
                            this.update(cx, |bank, cx| bank.import(cx));
                        },
                    )
                };
                let rows: Vec<AnyElement> = self
                    .papers
                    .iter()
                    .enumerate()
                    .map(|(index, paper)| {
                        let selected = self.selected == Some(index);
                        let meta = [paper.grade.clone(), paper.subject.clone()]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>()
                            .join(" · ");
                        let this = this.clone();
                        div()
                            .id(("bank-paper", index))
                            .cursor_pointer()
                            .rounded_md()
                            .px_3()
                            .py_2()
                            .when(selected, |row| row.bg(theme.colors.selection))
                            .hover(|style| style.bg(theme.colors.hover))
                            .on_click(move |_, _, cx| {
                                this.update(cx, |bank, cx| bank.select(index, cx));
                            })
                            .child(div().text_sm().text_color(fg).child(paper.title.clone()))
                            .when(!meta.is_empty(), |row| {
                                row.child(div().text_xs().text_color(muted).child(meta))
                            })
                            .into_any_element()
                    })
                    .collect();
                let papers = match rows.is_empty() {
                    true => div()
                        .text_sm()
                        .text_color(muted)
                        .child(self.text(cx, "bank.papers.empty", &[]))
                        .into_any_element(),
                    false => div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(rows)
                        .into_any_element(),
                };
                let detail: Vec<AnyElement> = self
                    .detail
                    .iter()
                    .map(|document| {
                        let id = document.id.clone();
                        let this = this.clone();
                        div()
                            .id(SharedString::from(format!("bank-document-{}", document.id)))
                            .cursor_pointer()
                            .rounded_md()
                            .px_2()
                            .py_1()
                            .hover(|style| style.bg(theme.colors.hover))
                            .on_click(move |_, _, cx| {
                                this.update(cx, |bank, cx| bank.open_document(id.clone(), cx));
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(document.original_name.clone()),
                            )
                            .into_any_element()
                    })
                    .collect();
                let attachments: Vec<AnyElement> = self
                    .attachments
                    .iter()
                    .map(|attachment| {
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(attachment.name.clone())
                            .into_any_element()
                    })
                    .collect();
                let questions: Vec<AnyElement> = self
                    .blocks
                    .iter()
                    .map(|block| {
                        let status = match block.status.as_str() {
                            "confirmed" => self.text(cx, "bank.confirmed", &[]),
                            _ => self.text(cx, "bank.proposed", &[]),
                        };
                        let title = match (&block.number, &block.title) {
                            (Some(number), Some(title)) => format!("{number} {title}"),
                            (Some(number), None) => number.clone(),
                            (None, Some(title)) => title.clone(),
                            (None, None) => String::new(),
                        };
                        let buttons = [
                            (0u8, "✓"),
                            (2u8, "↑"),
                            (3u8, "↓"),
                            (4u8, "✂"),
                            (5u8, "⇄"),
                            (1u8, "×"),
                        ]
                        .into_iter()
                        .map(|(action, label)| {
                            let this = this.clone();
                            let id = block.id.clone();
                            Button::new(
                                SharedString::from(format!("bank-q-{action}-{}", block.id)),
                                label,
                            )
                            .on_click(move |_, _, cx| {
                                let id = id.clone();
                                this.update(cx, |bank, cx| {
                                    bank.block_action(id.clone(), action, cx);
                                });
                            })
                        })
                        .collect::<Vec<_>>();
                        let this = this.clone();
                        let id = block.id.clone();
                        div()
                            .id(SharedString::from(format!("bank-q-row-{}", block.id)))
                            .cursor_pointer()
                            .rounded_md()
                            .hover(|style| style.bg(theme.colors.hover))
                            .on_click(move |_, _, cx| {
                                let id = id.clone();
                                this.update(cx, |bank, cx| bank.select_block(id, cx));
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .pl(px((block.level.saturating_sub(1) as f32) * 16.0))
                            .child(div().text_xs().child(title))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child(status))
                                    .children(buttons),
                            )
                            .into_any_element()
                    })
                    .collect();
                let questions = (!questions.is_empty()).then(|| {
                    let confirm = {
                        let this = this.clone();
                        Button::new("bank-confirm-all", self.text(cx, "bank.confirm.all", &[]))
                            .on_click(move |_, _, cx| {
                                this.update(cx, |bank, cx| bank.confirm_all(cx));
                            })
                    };
                    let undo = {
                        let this = this.clone();
                        Button::new("bank-undo", "↶").on_click(move |_, _, cx| {
                            this.update(cx, |bank, cx| bank.undo(cx));
                        })
                    };
                    let redo = {
                        let this = this.clone();
                        Button::new("bank-redo", "↷").on_click(move |_, _, cx| {
                            this.update(cx, |bank, cx| bank.redo(cx));
                        })
                    };
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .rounded_lg()
                        .border_1()
                        .border_color(border)
                        .p_4()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(div().text_sm().text_color(muted).child(self.text(
                                    cx,
                                    "bank.questions",
                                    &[],
                                )))
                                .child(div().flex().gap_1().child(undo).child(redo).child(confirm)),
                        )
                        .children(questions)
                });
                let editor = self.block_selected.as_ref().and_then(|id| {
                    self.blocks.iter().find(|block| &block.id == id).map(|_| {
                        let save = {
                            let this = this.clone();
                            Button::new("bank-save-block", self.text(cx, "command.file.save", &[]))
                                .on_click(move |_, _, cx| {
                                    this.update(cx, |bank, cx| bank.save_block(cx));
                                })
                        };
                        div()
                            .flex()
                            .items_end()
                            .gap_2()
                            .rounded_lg()
                            .border_1()
                            .border_color(border)
                            .p_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child(self.text(
                                        cx,
                                        "bank.block.number",
                                        &[],
                                    )))
                                    .child(div().w_24().child(self.number_field.clone())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child(self.text(
                                        cx,
                                        "bank.meta.title",
                                        &[],
                                    )))
                                    .child(div().w_full().child(self.title_field.clone())),
                            )
                            .child(save)
                            .into_any_element()
                    })
                });
                let attachments = (!attachments.is_empty()).then(|| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .rounded_lg()
                        .border_1()
                        .border_color(border)
                        .p_4()
                        .children(attachments)
                });
                let detail = (!detail.is_empty()).then(|| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .rounded_lg()
                        .border_1()
                        .border_color(border)
                        .p_4()
                        .children(detail)
                });
                let meta_labels = (
                    self.text(cx, "bank.meta.title", &[]),
                    self.text(cx, "bank.meta.grade", &[]),
                    self.text(cx, "bank.meta.subject", &[]),
                    self.text(cx, "bank.meta.exam_at", &[]),
                    self.text(cx, "bank.meta.notes", &[]),
                );
                let field = |label: SharedString, input: Entity<TextInput>| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .w_full()
                        .child(div().text_xs().text_color(muted).child(label))
                        .child(div().w_full().child(input))
                        .into_any_element()
                };
                let save = {
                    let this = this.clone();
                    Button::new("bank-save-meta", self.text(cx, "command.file.save", &[])).on_click(
                        move |_, _, cx| {
                            this.update(cx, |bank, cx| bank.save_meta(cx));
                        },
                    )
                };
                let segment = {
                    let this = this.clone();
                    Button::new("bank-segment", self.text(cx, "bank.segment", &[])).on_click(
                        move |_, _, cx| {
                            this.update(cx, |bank, cx| bank.start_segment(cx));
                        },
                    )
                };
                let export = {
                    let this = this.clone();
                    Button::new("bank-export", self.text(cx, "command.file.export", &[])).on_click(
                        move |_, _, cx| {
                            this.update(cx, |bank, cx| bank.export_paper(cx));
                        },
                    )
                };
                let meta = self
                    .selected
                    .and_then(|index| self.papers.get(index))
                    .map(|_| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .rounded_lg()
                            .border_1()
                            .border_color(border)
                            .p_4()
                            .child(field(meta_labels.0.clone(), self.fields.title.clone()))
                            .child(field(meta_labels.1.clone(), self.fields.grade.clone()))
                            .child(field(meta_labels.2.clone(), self.fields.subject.clone()))
                            .child(field(meta_labels.3.clone(), self.fields.exam_at.clone()))
                            .child(field(meta_labels.4.clone(), self.fields.notes.clone()))
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(segment)
                                    .child(export)
                                    .child(save),
                            )
                            .into_any_element()
                    });
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(SearchInput::new("bank-search", &self.search))
                    .child({
                        let all = self.text(cx, "bank.filter.all", &[]);
                        let facet = |id: &'static str,
                                     label: SharedString,
                                     values: &[String],
                                     current: &Option<String>,
                                     field: usize| {
                            let this = this.clone();
                            let mut choices = vec![Choice::new(ALL, all.clone())];
                            choices.extend(
                                values
                                    .iter()
                                    .map(|value| Choice::new(value.clone(), value.clone())),
                            );
                            Select::new(id, choices)
                                .label(label)
                                .selected(current.clone().unwrap_or_else(|| ALL.into()))
                                .size(ControlSize::Sm)
                                .on_change(move |value, _, cx| {
                                    let chosen = (value.as_str() != ALL).then(|| value.to_string());
                                    this.update(cx, |bank, cx| {
                                        bank.set_facet(field, chosen, cx);
                                    });
                                })
                        };
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(facet(
                                "bank-filter-grade",
                                self.text(cx, "bank.meta.grade", &[]),
                                &self.facets.grades,
                                &self.grade,
                                0,
                            ))
                            .child(facet(
                                "bank-filter-subject",
                                self.text(cx, "bank.meta.subject", &[]),
                                &self.facets.subjects,
                                &self.subject,
                                1,
                            ))
                            .child(facet(
                                "bank-filter-year",
                                self.text(cx, "bank.filter.year", &[]),
                                &self.facets.school_years,
                                &self.school_year,
                                2,
                            ))
                            .child(facet(
                                "bank-filter-term",
                                self.text(cx, "bank.filter.term", &[]),
                                &self.facets.terms,
                                &self.term,
                                3,
                            ))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(muted)
                                    .child(library.root().display().to_string()),
                            )
                            .child(div().flex().gap_2().child(import).child(open).child(close)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .rounded_lg()
                            .border_1()
                            .border_color(border)
                            .bg(surface)
                            .p_4()
                            .child(div().text_sm().text_color(muted).child(self.text(
                                cx,
                                "bank.papers",
                                &[],
                            )))
                            .child(papers),
                    )
                    .children(meta)
                    .children(questions)
                    .children(editor)
                    .children(detail)
                    .children(attachments)
                    .into_any_element()
            }
        };
        div()
            .size_full()
            .p(px(24.0))
            .flex()
            .flex_col()
            .gap_3()
            .bg(theme.colors.bg)
            .when_some(self.error.clone(), |panel, error| {
                panel.child(div().text_sm().text_color(theme.colors.danger).child(error))
            })
            .child(body)
            .into_any_element()
    }
}

/// A paper being cut into questions.
struct Segmenting {
    paper_id: String,
    title: String,
    document_id: String,
    segment_id: String,
    start_page: i64,
    end_page: i64,
    engine: String,
    docx: PathBuf,
    analysis: Analysis,
    target_depth: u8,
    save_profile: bool,
    busy: bool,
    pages: Option<Vec<crate::questions::blocks::Page>>,
}

/// One document open in the window.
struct Viewer {
    name: String,
    view: OpenView,
}

/// A read-only document of one of the two engines.
enum OpenView {
    Word(Entity<WordView>),
    Pdf(Entity<crate::pdf::PdfView>),
}

/// A Word view with its question blocks drawn over it.
struct WordView {
    view: Entity<LokView>,
    blocks: Vec<QuestionBlock>,
    _sub: Subscription,
}

impl WordView {
    fn new(view: Entity<LokView>, blocks: Vec<QuestionBlock>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&view, |_, _, cx| cx.notify());
        Self {
            view,
            blocks,
            _sub: sub,
        }
    }
}

impl Render for WordView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (origin, pages, accent) = {
            let view = self.view.read(cx);
            (
                view.origin(),
                view.pages().to_vec(),
                cx.theme().colors.accent,
            )
        };
        let mut layers = Vec::new();
        for block in &self.blocks {
            let Ok(bbox) = serde_json::from_str::<BlockBox>(&block.bbox_json) else {
                continue;
            };
            for page in bbox.pages {
                let Some(rect) = pages.get(page.page.saturating_sub(1) as usize) else {
                    continue;
                };
                let twips = (
                    rect.0 + (page.x * 20.0) as i32,
                    rect.1 + (page.y * 20.0) as i32,
                    (page.w * 20.0) as i32,
                    (page.h * 20.0) as i32,
                );
                let screen = self.view.read(cx).screen_rect(twips);
                let at = screen.origin - origin;
                let fill = match block.level {
                    1 => accent.opacity(0.18),
                    _ => accent.opacity(0.08),
                };
                layers.push(
                    div()
                        .absolute()
                        .left(at.x)
                        .top(at.y)
                        .w(screen.size.width)
                        .h(screen.size.height)
                        .bg(fill)
                        .border_1()
                        .border_color(accent.opacity(0.5))
                        .into_any_element(),
                );
            }
        }
        div().relative().size_full().child(self.view.clone()).child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .block_mouse_except_scroll()
                .children(layers),
        )
    }
}

/// Writes `paper`'s originals and manifest to `path`.
fn export(library: &Library, paper: &Paper, path: &Path) -> io::Result<()> {
    use std::io::Write as _;
    let file = std::fs::File::create(path)?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    let documents = library.documents(&paper.id)?;
    let attachments = library.attachments(&paper.id)?;
    let segments = library.segments(&paper.id)?;
    let blocks = library.blocks(&paper.id)?;
    let manifest = serde_json::json!({
        "paper": {
            "id": paper.id,
            "title": paper.title,
            "grade": paper.grade,
            "subject": paper.subject,
            "exam_at": paper.exam_at,
            "notes": paper.notes,
            "segmentation_status": paper.segmentation_status,
        },
        "documents": documents.iter().map(|document| serde_json::json!({
            "name": document.original_name,
            "sha256": document.sha256,
            "engine": document.engine,
            "page_count": document.page_count,
        })).collect::<Vec<_>>(),
        "segments": segments.iter().map(|segment| serde_json::json!({
            "kind": segment.kind,
            "start_page": segment.start_page,
            "end_page": segment.end_page,
        })).collect::<Vec<_>>(),
        "blocks": blocks.iter().map(|block| serde_json::json!({
            "level": block.level,
            "number": block.number,
            "title": block.title,
            "start_page": block.start_page,
            "end_page": block.end_page,
            "status": block.status,
        })).collect::<Vec<_>>(),
    });
    zip.start_file("paper.json", options).map_err(zip_error)?;
    zip.write_all(
        serde_json::to_string_pretty(&manifest)
            .unwrap_or_default()
            .as_bytes(),
    )?;
    for (at, document) in documents.iter().enumerate() {
        zip.start_file(
            format!("documents/{at}-{}", document.original_name),
            options,
        )
        .map_err(zip_error)?;
        let mut source = std::fs::File::open(library.root().join(&document.blob_path))?;
        std::io::copy(&mut source, &mut zip)?;
    }
    for (at, attachment) in attachments.iter().enumerate() {
        zip.start_file(format!("attachments/{at}-{}", attachment.name), options)
            .map_err(zip_error)?;
        let mut source = std::fs::File::open(library.root().join(&attachment.blob_path))?;
        std::io::copy(&mut source, &mut zip)?;
    }
    zip.finish().map_err(zip_error)?;
    Ok(())
}

fn zip_error(error: zip::result::ZipError) -> io::Error {
    io::Error::other(format!("zip: {error}"))
}

/// Splits a block's pages in two, or none when it is too small.
fn split_pages(pages: &[BlockPage]) -> Option<(Vec<BlockPage>, Vec<BlockPage>)> {
    if pages.is_empty() {
        return None;
    }
    if pages.len() > 1 {
        return Some((pages[..1].to_vec(), pages[1..].to_vec()));
    }
    let page = pages[0].clone();
    if page.h < 8.0 {
        return None;
    }
    let half = page.h / 2.0;
    let first = vec![BlockPage {
        h: half,
        ..page.clone()
    }];
    let second = vec![BlockPage {
        y: page.y + half,
        h: half,
        ..page
    }];
    Some((first, second))
}

/// Appends `second` to `first`, joining a shared page.
fn merge_pages(first: &mut Vec<BlockPage>, second: Vec<BlockPage>) {
    for page in second {
        if let Some(last) = first.last_mut()
            && last.page == page.page
        {
            let end = (page.y + page.h).max(last.y + last.h);
            last.h = end - last.y;
            continue;
        }
        first.push(page);
    }
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct BlockBox {
    column: u8,
    pages: Vec<BlockPage>,
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct BlockPage {
    page: i64,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl OpenView {
    fn into_any(self) -> AnyView {
        match self {
            OpenView::Word(view) => view.into(),
            OpenView::Pdf(view) => view.into(),
        }
    }

    fn element(&self) -> AnyElement {
        match self {
            OpenView::Word(view) => view.clone().into_any_element(),
            OpenView::Pdf(view) => view.clone().into_any_element(),
        }
    }

    fn copy(&self, cx: &mut App) {
        match self {
            OpenView::Word(view) => {
                view.update(cx, |view, cx| {
                    view.view.update(cx, |view, _| view.copy(false));
                });
            }
            OpenView::Pdf(view) => {
                view.update(cx, |view, _| view.copy());
            }
        }
    }

    fn copy_text(&self, cx: &mut App) {
        match self {
            OpenView::Word(view) => {
                view.update(cx, |view, cx| {
                    view.view.update(cx, |view, _| view.copy_plain());
                });
            }
            OpenView::Pdf(view) => {
                view.update(cx, |view, _| view.copy());
            }
        }
    }

    fn copy_image(&self, cx: &mut App) {
        if let OpenView::Word(view) = self {
            view.update(cx, |view, cx| {
                view.view.update(cx, |view, _| view.copy_image());
            });
        }
    }
}

/// A trimmed field, absent when empty.
fn optional(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// The libraries this app has opened, last first.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
struct Libraries {
    recent: Vec<String>,
    last: Option<String>,
}

impl Libraries {
    fn path() -> Option<PathBuf> {
        ely_platform::data_dir(AppId::Bank)
            .ok()
            .map(|dir| dir.join("libraries.json"))
    }

    fn load() -> Result<Self, String> {
        let Some(path) = Self::path() else {
            return Ok(Self::default());
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|error| format!("{} is not a library list: {error}", path.display())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("the library list did not read: {error}")),
        }
    }

    fn remember(&mut self, root: &Path) {
        let root = root.display().to_string();
        self.recent.retain(|other| other != &root);
        self.recent.insert(0, root.clone());
        self.recent.truncate(10);
        self.last = Some(root);
    }

    fn save(&self) -> io::Result<()> {
        let Some(path) = Self::path() else {
            return Err(io::Error::other("there is no data folder"));
        };
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|error| io::Error::other(format!("the library list: {error}")))?;
        let mut temp = tempfile::NamedTempFile::new_in(
            path.parent()
                .ok_or_else(|| io::Error::other("the library list has no folder"))?,
        )?;
        use std::io::Write as _;
        temp.write_all(text.as_bytes())?;
        temp.persist(&path).map_err(|error| error.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_export_holds_the_original_and_the_manifest() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let mut library = Library::open(dir.path()).expect("the library");
        let paper = library
            .create_paper(&crate::store::model::NewPaper {
                title: "Math".into(),
                ..Default::default()
            })
            .expect("a paper");
        let source = dir.path().join("source.pdf");
        std::fs::write(&source, b"%PDF-1.4").expect("the source");
        library
            .add_document(
                &crate::store::model::NewDocument {
                    paper_id: paper.id.clone(),
                    original_name: "source.pdf".into(),
                    mime: "application/pdf".into(),
                    engine: "mupdf".into(),
                    page_sizes: "[[1.0,2.0]]".into(),
                    page_count: 1,
                    fingerprint: None,
                },
                &source,
            )
            .expect("the document");
        let target = dir.path().join("paper.zip");
        export(&library, &paper, &target).expect("the export");
        let file = std::fs::File::open(&target).expect("the zip");
        let mut zip = zip::ZipArchive::new(file).expect("the zip reads");
        assert!(zip.by_name("paper.json").is_ok());
        assert!(zip.by_name("documents/0-source.pdf").is_ok());
    }

    #[test]
    fn a_block_splits_at_its_middle() {
        let page = BlockPage {
            page: 1,
            x: 0.0,
            y: 10.0,
            w: 100.0,
            h: 100.0,
        };
        let (first, second) = split_pages(&[page]).expect("a split");
        assert_eq!(first[0].h, 50.0);
        assert_eq!(second[0].y, 60.0);
        assert_eq!(second[0].h, 50.0);
    }

    #[test]
    fn merging_pages_joins_their_shared_page() {
        let mut first = vec![BlockPage {
            page: 1,
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 50.0,
        }];
        merge_pages(
            &mut first,
            vec![BlockPage {
                page: 1,
                x: 0.0,
                y: 50.0,
                w: 100.0,
                h: 40.0,
            }],
        );
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].h, 90.0);
    }

    #[test]
    fn a_remembered_library_is_first_and_only_once() {
        let mut libraries = Libraries::default();
        libraries.remember(Path::new("E:/one"));
        libraries.remember(Path::new("E:/two"));
        libraries.remember(Path::new("E:/one"));
        assert_eq!(libraries.recent, ["E:/one", "E:/two"]);
        assert_eq!(libraries.last.as_deref(), Some("E:/one"));
    }
}
