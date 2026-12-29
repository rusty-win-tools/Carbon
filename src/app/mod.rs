mod canvas;
mod layers;
mod workspace;

use canvas::{Canvas, View};
use carbon::{
    Corners, Event, InkOptions, Job, Loaded, Overlay, Placement, Processed, Search, Visibility,
    Worker,
};
use pulse_ui::{
    Shell, eframe,
    egui::{self, *},
};
use std::path::{Path, PathBuf};

const PHOTO_TYPES: &[&str] = &["jpg", "jpeg", "png", "webp", "bmp", "tif", "tiff"];
const MAX_PHOTOS: usize = 32;

pub struct Carbon {
    shell: Shell,
    tab: usize,
    worker: Worker,
    busy: Option<Work>,
    paused: bool,
    progress: (String, f32),
    error: Option<String>,
    action: Option<Action>,
    confirm: Option<Confirm>,
    quitting: bool,
    dirty: bool,
    original: Option<Loaded>,
    existing: Vec<Visibility>,
    photos: Vec<Photo>,
    selected: usize,
    cutoff: u8,
    canvas: Canvas,
    review: Canvas,
    page: usize,
    refresh: bool,
}

struct Photo {
    path: PathBuf,
    result: Option<Processed>,
    failure: Option<String>,
    place: Placement,
    options: InkOptions,
    checked: bool,
    state: Visibility,
}

#[derive(PartialEq)]
enum Status {
    Queued,
    Error,
    Edited,
    NoInk,
    Review,
    Ready,
    Omitted,
}

impl Status {
    fn text(&self) -> &'static str {
        match self {
            Self::Queued => "Waiting",
            Self::Error => "Read error",
            Self::Edited => "Apply edits",
            Self::NoInk => "No ink",
            Self::Review => "Check match",
            Self::Ready => "Ready",
            Self::Omitted => "Omitted",
        }
    }

    fn blocks(&self) -> bool {
        !matches!(self, Self::Ready | Self::Omitted)
    }
}

impl Photo {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            result: None,
            failure: None,
            checked: false,
            state: Visibility::Shown,
            options: InkOptions::default(),
            place: Placement {
                page: 0,
                corners: Corners::FRAME,
                auto_align: true,
            },
        }
    }

    fn edited(&self) -> bool {
        self.result
            .as_ref()
            .is_some_and(|r| r.estimate.placement != self.place || r.options != self.options)
    }

    fn needs_review(&self, cutoff: u8) -> bool {
        self.result.as_ref().is_some_and(|r| {
            r.estimate.manual
                || r.estimate.confidence * 100. < cutoff as f32
                || r.ink.coverage() > 0.055
        })
    }

    fn status(&self, cutoff: u8) -> Status {
        if self.state == Visibility::Omit {
            return Status::Omitted;
        }
        if self.failure.is_some() {
            return Status::Error;
        }
        let Some(r) = &self.result else {
            return Status::Queued;
        };
        if self.edited() {
            return Status::Edited;
        }
        if r.ink.coverage() == 0. {
            return Status::NoInk;
        }
        if !self.checked && self.needs_review(cutoff) {
            return Status::Review;
        }
        Status::Ready
    }

    fn search(&self) -> Search {
        match &self.result {
            Some(r) if r.estimate.placement == self.place => Search::Retune(r.estimate),
            Some(_) => Search::Place(self.place),
            None => Search::Automatic,
        }
    }
}

enum Action {
    ChoosePdf,
    ChoosePhotos,
    Save,
    Process(usize, Search),
    Remove(usize),
    Inspect(usize),
    Page(usize),
    Toggle(usize),
}

enum Work {
    Open(Vec<PathBuf>),
    Photo(usize),
    Page(usize),
    Save,
}

enum Confirm {
    Replace(PathBuf, Vec<PathBuf>),
    Remove(usize),
    Quit,
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl Carbon {
    pub fn new(cc: &eframe::CreationContext<'_>, shell: Shell) -> Self {
        let mut app = Self {
            shell,
            tab: 0,
            worker: Worker::start(&cc.egui_ctx),
            busy: None,
            paused: false,
            progress: (String::new(), 0.),
            error: None,
            action: None,
            confirm: None,
            quitting: false,
            dirty: false,
            original: None,
            existing: vec![],
            photos: vec![],
            selected: 0,
            cutoff: 60,
            canvas: Canvas::default(),
            review: Canvas::default(),
            page: 0,
            refresh: false,
        };
        app.import(std::env::args_os().skip(1).map(PathBuf::from).collect());
        app
    }

    fn send(&mut self, job: Job, work: Work) {
        if self.worker.send(job) {
            self.progress = ("Starting…".into(), 0.);
            self.busy = Some(work);
        } else {
            self.paused = true;
            self.refresh = false;
            self.error = Some("The processing worker stopped. Restart Carbon to try again.".into());
        }
    }

    fn process(&mut self, i: usize, search: Search) {
        let photo = &self.photos[i];
        self.send(
            Job::Process {
                path: photo.path.clone(),
                search,
                options: photo.options,
            },
            Work::Photo(i),
        );
    }

    fn run_next(&mut self) {
        if self.busy.is_some() || self.original.is_none() || self.confirm.is_some() || self.quitting
        {
            return;
        }
        if !self.paused
            && let Some(i) = self
                .photos
                .iter()
                .position(|p| p.status(self.cutoff) == Status::Queued)
        {
            self.process(i, Search::Automatic);
        } else if self.refresh && (self.tab == 2 || (self.tab == 0 && self.photos.is_empty())) {
            self.refresh = false;
            self.send(
                Job::Page {
                    index: self.page,
                    existing: self.existing.clone(),
                },
                Work::Page(self.page),
            );
        }
    }

    fn import(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if self.busy.is_some() {
            self.shell
                .notice("Finish or cancel the current task before adding files.");
            return;
        }
        self.error = None;
        let mut pdf = None;
        let mut photos = Vec::new();
        for path in paths {
            let ext = path
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            if ext == "pdf" {
                if pdf.is_some() {
                    self.error = Some("Add one original PDF at a time.".into());
                    return;
                }
                pdf = Some(path);
            } else if PHOTO_TYPES.contains(&ext.as_str()) {
                photos.push(path);
            } else {
                self.shell.notice(format!(
                    "Skipped {}. Choose a PDF or supported photo.",
                    name(&path)
                ));
            }
        }
        if let Some(path) = pdf {
            if self.original.is_some() && (!self.photos.is_empty() || self.dirty) {
                self.confirm = Some(Confirm::Replace(path, photos));
            } else {
                self.send(Job::Open(path), Work::Open(photos));
            }
        } else if !photos.is_empty() {
            self.add(photos);
        }
    }

    fn add(&mut self, paths: Vec<PathBuf>) {
        let start = self.photos.len();
        for path in paths {
            if self.photos.len() >= MAX_PHOTOS {
                self.error = Some(format!(
                    "Only {MAX_PHOTOS} photos fit in one batch. Save this copy, then reopen it to add the rest."
                ));
                break;
            }
            if !self.photos.iter().any(|p| p.path == path) {
                self.photos.push(Photo::new(path));
            } else {
                self.shell
                    .notice(format!("{} is already in the queue.", name(&path)));
            }
        }
        if self.photos.len() > start {
            self.inspect(start);
            self.paused = false;
            self.dirty = true;
        }
    }

    fn inspect(&mut self, i: usize) {
        self.selected = i;
        self.tab = 0;
        self.canvas = Canvas::default();
    }

    fn receive(&mut self) {
        while let Some(event) = self.worker.next_event() {
            if let Event::Progress(message, fraction) = event {
                self.progress = (message, fraction);
                continue;
            }
            let work = self.busy.take();
            match event {
                Event::Loaded(book) => {
                    if self.original.is_some() {
                        self.photos.clear();
                        self.dirty = false;
                    }
                    self.existing = book.existing.iter().map(|s| s.visibility).collect();
                    self.refresh = !self.existing.is_empty();
                    self.original = Some(book);
                    self.page = 0;
                    self.review = Canvas::default();
                    self.inspect(0);
                    self.paused = false;
                    if let Some(Work::Open(extra)) = work {
                        self.add(extra);
                    }
                    if self.photos.is_empty() && !self.existing.is_empty() {
                        self.tab = 1;
                    }
                }
                Event::Processed(data) => {
                    if let Some(Work::Photo(i)) = work {
                        let photo = &mut self.photos[i];
                        photo.place = data.estimate.placement;
                        photo.options = data.options;
                        photo.checked = false;
                        photo.result = Some(data);
                        photo.failure = None;
                        self.dirty = true;
                        if self.selected == i && self.canvas.view == View::Corners {
                            self.canvas.set(View::Overlay);
                        }
                    }
                }
                Event::Page(i, page) => {
                    self.original.as_mut().unwrap().page = page;
                    self.page = i;
                    self.review.fit();
                }
                Event::Saved(path) => {
                    self.dirty = false;
                    self.shell
                        .notice(format!("Saved a new PDF: {}", path.display()));
                }
                Event::Cancelled => {
                    self.paused = true;
                    self.shell
                        .notice("Stopped. Completed layers are still available.");
                }
                Event::Failed(message) => {
                    if let Some(Work::Photo(i)) = work
                        && self.photos[i].result.is_none()
                    {
                        self.photos[i].failure = Some(message);
                    } else {
                        self.error = Some(message);
                    }
                }
                Event::Progress(..) => unreachable!(),
            }
        }
    }

    fn save_blocker(&self) -> Option<String> {
        let Some(book) = &self.original else {
            return Some("Open a PDF first.".into());
        };
        if let Some(photo) = self.photos.iter().find(|p| p.status(self.cutoff).blocks()) {
            return Some(format!(
                "{}: {}. Resolve this layer or omit it.",
                name(&photo.path),
                photo.status(self.cutoff).text()
            ));
        }
        if self.photos.iter().all(|p| p.state == Visibility::Omit)
            && book
                .existing
                .iter()
                .map(|l| l.visibility)
                .eq(self.existing.iter().copied())
        {
            return Some("Add ink or change an existing layer before saving a copy.".into());
        }
        None
    }

    fn save(&mut self, frame: &eframe::Frame) {
        if let Some(reason) = self.save_blocker() {
            self.shell.notice(reason);
            if let Some(i) = self
                .photos
                .iter()
                .position(|p| p.status(self.cutoff).blocks())
            {
                self.inspect(i);
            }
            return;
        }
        let source = &self.original.as_ref().unwrap().path;
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let mut dialog = rfd::FileDialog::new()
            .set_parent(frame)
            .set_title("Save a new PDF • existing files are protected")
            .set_file_name(format!("{stem} - notes.pdf"))
            .add_filter("PDF", &["pdf"]);
        if let Some(dir) = source.parent() {
            dialog = dialog.set_directory(dir);
        }
        if let Some(mut path) = dialog.save_file() {
            if path.extension().is_none() {
                path.set_extension("pdf");
            }
            let layers = self
                .photos
                .iter()
                .filter(|p| p.state != Visibility::Omit)
                .map(|p| {
                    let data = p.result.as_ref().unwrap();
                    Overlay {
                        page: data.estimate.placement.page,
                        visibility: p.state,
                        ink: data.ink.clone(),
                    }
                })
                .collect();
            self.send(
                Job::Save {
                    path,
                    existing: self.existing.clone(),
                    layers,
                },
                Work::Save,
            );
        }
    }

    fn act(&mut self, frame: &eframe::Frame, action: Action) {
        if let Action::Inspect(i) = action {
            self.inspect(i);
            return;
        }
        if self.busy.is_some() || self.confirm.is_some() {
            return;
        }
        self.error = None;
        match action {
            Action::ChoosePdf => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_parent(frame)
                    .add_filter("Original PDF", &["pdf"])
                    .pick_file()
                {
                    self.import(vec![path]);
                }
            }
            Action::ChoosePhotos => {
                if let Some(files) = rfd::FileDialog::new()
                    .set_parent(frame)
                    .add_filter("Printout photos", PHOTO_TYPES)
                    .pick_files()
                {
                    self.import(files);
                }
            }
            Action::Save => self.save(frame),
            Action::Process(i, search) => self.process(i, search),
            Action::Remove(i) => self.confirm = Some(Confirm::Remove(i)),
            Action::Page(index) => {
                self.tab = 2;
                self.refresh = false;
                self.send(
                    Job::Page {
                        index,
                        existing: self.existing.clone(),
                    },
                    Work::Page(index),
                );
            }
            Action::Toggle(i) => {
                let photo = &mut self.photos[i];
                photo.state = if photo.state == Visibility::Shown {
                    Visibility::Hidden
                } else {
                    Visibility::Shown
                };
                self.dirty = true;
            }
            Action::Inspect(_) => unreachable!(),
        }
    }

    fn confirmation(&mut self, ctx: &egui::Context) {
        let Some(which) = &self.confirm else {
            return;
        };
        let (title, detail, button) = match which {
            Confirm::Replace(path, _) => (
                "Replace this session?",
                format!(
                    "Opening {} clears the photo queue and all current edits. No files will be changed.",
                    name(path)
                ),
                "Open PDF",
            ),
            Confirm::Remove(i) => (
                "Remove this layer?",
                format!(
                    "Remove {} and its settings from this session? The photo and PDF stay on disk.",
                    name(&self.photos[*i].path)
                ),
                "Remove",
            ),
            Confirm::Quit => (
                "Close without saving?",
                "The current queue and unsaved layer edits will be discarded.".into(),
                "Close",
            ),
        };
        let mut yes = false;
        let t = self.shell.t;
        let closed = pulse_ui::dialog(ctx, t, title, |ui| {
            ui.label(detail);
            ui.horizontal(|ui| {
                yes = ui.button(RichText::new(button).color(t.danger)).clicked();
                ui.button("Cancel").clicked() || yes
            })
            .inner
        });
        if closed {
            let choice = self.confirm.take().unwrap();
            if yes {
                match choice {
                    Confirm::Replace(path, extra) => self.send(Job::Open(path), Work::Open(extra)),
                    Confirm::Remove(i) => {
                        self.photos.remove(i);
                        self.inspect(
                            self.selected
                                .saturating_sub(usize::from(i < self.selected))
                                .min(self.photos.len().saturating_sub(1)),
                        );
                        self.dirty = !self.photos.is_empty()
                            || self.original.as_ref().is_some_and(|book| {
                                !book
                                    .existing
                                    .iter()
                                    .map(|s| s.visibility)
                                    .eq(self.existing.iter().copied())
                            });
                    }
                    Confirm::Quit => {
                        self.quitting = true;
                        self.worker.cancel();
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                }
            }
        }
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if self.confirm.is_some() || ctx.wants_keyboard_input() {
            return;
        }
        let ctrl = |key| ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, key));
        let key = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        if ctrl(Key::O) {
            self.action = Some(Action::ChoosePdf);
        }
        if ctrl(Key::I) {
            self.action = Some(Action::ChoosePhotos);
        }
        if ctrl(Key::S) {
            self.action = Some(Action::Save);
        }
        if self.tab == 2
            && let Some(book) = &self.original
        {
            if key(Key::PageUp) && self.page > 0 {
                self.action = Some(Action::Page(self.page - 1));
            }
            if key(Key::PageDown) && self.page + 1 < book.pages {
                self.action = Some(Action::Page(self.page + 1));
            }
        }
        if self.tab != 0 || self.photos.is_empty() {
            return;
        }
        if key(Key::PageUp) {
            self.inspect(self.selected.saturating_sub(1));
        }
        if key(Key::PageDown) {
            self.inspect((self.selected + 1).min(self.photos.len() - 1));
        }
        for (code, mode) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5]
            .into_iter()
            .zip(View::ALL)
        {
            if key(code) {
                self.canvas.set(mode);
            }
        }
        if key(Key::H) {
            self.action = Some(Action::Toggle(self.selected));
        }
        if key(Key::Delete) {
            self.action = Some(Action::Remove(self.selected));
        }
        let photo = &self.photos[self.selected];
        if key(Key::Enter) && photo.edited() && photo.place.corners.valid() {
            self.action = Some(Action::Process(self.selected, photo.search()));
        }
    }
}

impl eframe::App for Carbon {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.receive();
        if !self.quitting && ctx.input(|i| i.viewport().close_requested()) {
            if matches!(self.busy, Some(Work::Save)) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.shell.notice("Wait for the PDF copy to finish saving.");
            } else if self.dirty || self.photos.iter().any(Photo::edited) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.confirm = Some(Confirm::Quit);
            }
        }
        if self.confirm.is_none() {
            self.import(pulse_ui::dropped(ctx));
        }
        self.keyboard(ctx);
        self.shell.nav(
            ctx,
            &mut self.tab,
            &[
                ("\u{e70f}", "Match & refine"),
                ("\u{e81e}", "Layers"),
                ("\u{e8a5}", "Page review"),
                ("\u{e897}", "Guide"),
            ],
            "Ctrl+O   Open PDF\nCtrl+I    Add photos\nCtrl+S   Save as",
        );
        pulse_ui::body(self.shell.t).show(ctx, |ui| {
            self.toolbar(ui);
            match self.tab {
                0 => self.workspace(ui),
                1 => self.layers(ui),
                2 => self.pages(ui),
                _ => self.guide(ui),
            }
        });
        if let Some(action) = self.action.take() {
            self.act(frame, action);
            ctx.request_repaint();
        }
        self.confirmation(ctx);
        self.run_next();
        self.shell.finish(ctx);
    }
}
