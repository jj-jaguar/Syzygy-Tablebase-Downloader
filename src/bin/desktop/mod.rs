mod view;

use crate::Options;
use iced::{Subscription, Task, clipboard, time, window};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use syzygy_manager::catalog::{self, Generation, Kind, Mirror, Table};
use syzygy_manager::catalog_view;
use syzygy_manager::jobs::{self, Event, Job, Mode, Progress, ResultKind, Summary};
use syzygy_manager::storage::{self, Inventory};
use syzygy_manager::transfer::{Client, Control, Stage, Stop};

const PAGE_SIZE: usize = 18;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Page {
    Library,
    Transfers,
    Settings,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum RunState {
    Running,
    Pausing,
    Paused,
    Cancelling,
    Cancelled,
    Complete,
    Incomplete,
}

impl RunState {
    fn label(self) -> &'static str {
        match self {
            Self::Running => "Working",
            Self::Pausing => "Pausing safely…",
            Self::Paused => "Paused",
            Self::Cancelling => "Stopping securely…",
            Self::Cancelled => "Cancelled",
            Self::Complete => "Verified complete",
            Self::Incomplete => "Needs attention",
        }
    }

    fn busy(self) -> bool {
        matches!(self, Self::Running | Self::Pausing | Self::Cancelling)
    }
}

struct History {
    job: Job,
    status: RunState,
    outcome: Summary,
    checks: BTreeMap<&'static str, ResultKind>,
    todo: Vec<Table>,
    progress: Option<Progress>,
    control: Control,
    started: Instant,
    error: Option<String>,
}

impl History {
    fn retry_tables(&self) -> Vec<Table> {
        self.job
            .tables
            .iter()
            .filter(|t| self.checks.get(t.name).is_none_or(|k| !k.good()))
            .cloned()
            .collect()
    }
}

struct Confirm {
    job: Job,
    bulk: bool,
    space: Option<(u64, u64)>,
    text: String,
    override_space: bool,
}

impl Confirm {
    fn valid(&self) -> bool {
        (!self.bulk || self.text.trim() == "DOWNLOAD")
            && (self.space.is_none() || self.override_space)
    }
}

enum Incoming {
    Work(Event),
    Done(Result<Box<Summary>, String>),
    Scan(PathBuf, Result<Box<Inventory>, String>),
    PickFolder(Option<PathBuf>),
    Update(Result<Option<String>, String>),
}

#[derive(Debug, Clone)]
pub enum Message {
    Tick,
    Navigate(Page),
    Path(String),
    Browse,
    Refresh,
    Generation(Generation),
    Format(Kind),
    Query(String),
    OnlySelected(bool),
    Toggle(&'static str, bool),
    SelectResults,
    ClearResults,
    PageNext,
    PagePrevious,
    Start(Mode),
    Mirror(Mirror),
    Awake(bool),
    Scale(f32),
    UpdatesEnabled(bool),
    CheckUpdate,
    Copy(String),
    OpenReleases,
    Pause,
    Resume,
    Cancel,
    Retry,
    CloseRequested(window::Id),
    CloseStay,
    CloseConfirm,
    Window(window::Id),
    WindowSize(iced::Size),
    ConfirmText(String),
    OverrideSpace(bool),
    ConfirmStart,
    ConfirmBack,
    SmokeImage(iced::window::Screenshot),
}

struct Smoke {
    out: PathBuf,
    step: u8,
    began: Instant,
    at: Instant,
    captured: bool,
}

pub struct Desk {
    tables: &'static [Table],
    page: Page,
    generation: Generation,
    kind: Kind,
    query: String,
    page_index: usize,
    only_selected: bool,
    selected: BTreeSet<&'static str>,
    root: String,
    picking: bool,
    mirror: Mirror,
    awake: bool,
    scale: f32,
    updates_enabled: bool,
    update_busy: bool,
    update_message: String,
    new_release: Option<String>,
    notice: Option<String>,
    layout: Option<window::Id>,
    width: f32,
    confirm: Option<Confirm>,
    closing_prompt: Option<window::Id>,
    close_after: Option<window::Id>,
    history: Option<History>,
    results: BTreeMap<&'static str, (ResultKind, String)>,
    inventory: Option<Inventory>,
    rescanning: Option<PathBuf>,
    rescan_at: Option<Instant>,
    log: VecDeque<String>,
    tx: Sender<Incoming>,
    rx: Receiver<Incoming>,
    smoke: Option<Smoke>,
}

impl Desk {
    pub fn boot(options: Options) -> (Self, Task<Message>) {
        let (tx, rx) = mpsc::channel();
        let data = catalog::bundled();
        let now = Instant::now();
        let smoke = options
            .desktop_smoke
            .filter(|_| std::env::var("SYZYGY_DESKTOP_SMOKE").as_deref() == Ok("1"))
            .map(|out| Smoke {
                out,
                step: 0,
                began: now,
                at: now,
                captured: false,
            });
        let mut desk = Self {
            tables: data.unwrap_or(&[]),
            notice: data.err().map(ToString::to_string),
            page: Page::Library,
            generation: Generation::Small,
            kind: Kind::Both,
            query: String::new(),
            page_index: 0,
            only_selected: false,
            selected: BTreeSet::new(),
            root: options
                .library
                .map_or_else(String::new, |p| p.to_string_lossy().into_owned()),
            picking: false,
            mirror: Mirror::Lichess,
            awake: false,
            scale: 1.0,
            updates_enabled: !options.no_update && smoke.is_none(),
            update_busy: false,
            update_message: String::new(),
            new_release: None,
            layout: None,
            width: 1170.,
            confirm: None,
            closing_prompt: None,
            close_after: None,
            history: None,
            results: BTreeMap::new(),
            inventory: None,
            rescanning: None,
            rescan_at: Some(now),
            log: VecDeque::new(),
            tx,
            rx,
            smoke,
        };
        if desk.updates_enabled {
            desk.check_update();
        }
        (desk, Task::none())
    }

    pub fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            if self.busy()
                || self.rescanning.is_some()
                || self.rescan_at.is_some()
                || self.update_busy
                || self.smoke.is_some()
                || self.picking
            {
                time::every(Duration::from_millis(100)).map(|_| Message::Tick)
            } else {
                Subscription::none()
            },
            window::open_events().map(Message::Window),
            window::resize_events().map(|(_, size)| Message::WindowSize(size)),
            window::close_requests().map(Message::CloseRequested),
        ])
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    fn compact(&self) -> bool {
        self.width / self.scale < 1000.
    }

    fn base(&self) -> Option<PathBuf> {
        let raw = self.root.trim().trim_matches('"');
        (!raw.trim().is_empty()).then(|| PathBuf::from(raw))
    }

    fn filter(&self) -> Vec<&Table> {
        self.tables
            .iter()
            .filter(|t| {
                catalog_view::matches(t, self.generation, self.kind, &self.query)
                    && (!self.only_selected || self.selected.contains(t.name))
            })
            .collect()
    }

    fn busy(&self) -> bool {
        self.history.as_ref().is_some_and(|h| h.status.busy())
    }

    fn paused(&self) -> bool {
        self.history
            .as_ref()
            .is_some_and(|h| h.status == RunState::Paused)
    }

    fn select_rows(&self) -> Vec<Table> {
        self.tables
            .iter()
            .filter(|t| self.selected.contains(t.name))
            .cloned()
            .collect()
    }

    fn set_path(&mut self, root: String) {
        if self.busy() || self.paused() || self.root == root || self.confirm.is_some() {
            return;
        }
        self.root = root;
        self.inventory = None;
        self.results.clear();
        // Keep the previous transfer's log, but never let Retry target an old path.
        self.history = None;
        self.notice = None;
        self.rescan_at = Some(Instant::now() + Duration::from_millis(380));
    }

    fn scan(&mut self) {
        if self.rescanning.is_some() || self.busy() {
            return;
        }
        self.rescan_at = None;
        let Some(root) = self.base() else { return };
        self.rescanning = Some(root.clone());
        let sender = self.tx.clone();
        let tables = self.tables;
        std::thread::spawn(move || {
            let checked = storage::inspect(&root, tables)
                .map(Box::new)
                .map_err(|e| e.to_string());
            let _ = sender.send(Incoming::Scan(root, checked));
        });
    }

    fn check_update(&mut self) {
        if self.update_busy || !self.updates_enabled {
            return;
        }
        self.update_busy = true;
        self.update_message = "Checking the latest published stable version…".into();
        let sender = self.tx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(Incoming::Update(syzygy_manager::platform::latest_release()));
        });
    }

    fn append_log(&mut self, line: String) {
        if self.log.len() >= 500 {
            self.log.pop_front();
        }
        self.log.push_back(line);
    }

    fn make_job(&self, mode: Mode) -> Option<Job> {
        Some(Job {
            mode,
            root: self.base()?,
            tables: self.select_rows(),
            mirror: self.mirror,
            awake: self.awake,
            allow_large: false,
            allow_low_space: false,
        })
    }

    fn offer(&mut self, job: Job) {
        if job.tables.is_empty() || self.busy() {
            return;
        }
        if job.mode == Mode::Verify {
            self.launch(job, false);
            return;
        }
        let Some(inventory) = &self.inventory else {
            self.notice = Some(
                "Let the disk scan finish before downloading, or choose a valid folder.".into(),
            );
            return;
        };
        let need = job
            .tables
            .iter()
            .map(|t| inventory.remaining.get(t.name).copied().unwrap_or(t.size))
            .sum::<u64>();
        let bulk = jobs::needs_bulk_confirmation(&job) && !job.allow_large;
        let space =
            (need > inventory.free && !job.allow_low_space).then_some((need, inventory.free));
        if bulk || space.is_some() {
            self.confirm = Some(Confirm {
                job,
                bulk,
                space,
                text: String::new(),
                override_space: false,
            });
        } else {
            self.launch(job, false);
        }
    }

    fn launch(&mut self, job: Job, carry: bool) {
        let control = Control::default();
        let next_control = control.clone();
        let sender = self.tx.clone();
        let task = job.clone();
        std::thread::spawn(move || {
            let outcome = jobs::run(&task, &next_control, &Client::default(), |event| {
                let _ = sender.send(Incoming::Work(event));
            })
            .map(Box::new)
            .map_err(|e| e.to_string());
            let _ = sender.send(Incoming::Done(outcome));
        });
        if carry && let Some(h) = &mut self.history {
            h.control = control;
            h.status = RunState::Running;
            h.progress = None;
            h.job.mirror = job.mirror;
            h.started = Instant::now();
            h.error = None;
        } else {
            self.history = Some(History {
                job: job.clone(),
                status: RunState::Running,
                outcome: Summary::default(),
                checks: BTreeMap::new(),
                todo: Vec::new(),
                progress: None,
                control,
                started: Instant::now(),
                error: None,
            });
            self.log.clear();
        }
        self.page = Page::Transfers;
        self.notice = None;
        self.append_log(format!(
            "{} started · {} files · {}",
            job.mode.label(),
            job.tables.len(),
            job.root.display()
        ));
    }

    fn handle_worker(&mut self, incoming: Incoming) -> Task<Message> {
        match incoming {
            Incoming::Work(Event::Log(s)) => self.append_log(s),
            Incoming::Work(Event::Status(name, kind, detail)) => {
                if let Some(h) = &mut self.history {
                    h.checks.insert(name, kind);
                }
                self.append_log(format!("{} · {name} · {detail}", kind.label()));
                self.results.insert(name, (kind, detail));
            }
            Incoming::Work(Event::Progress(p)) => {
                if let Some(h) = &mut self.history {
                    h.progress = Some(p);
                }
            }
            Incoming::Done(result) => {
                let mut status_line = String::new();
                if let Some(h) = &mut self.history {
                    h.progress = None;
                    match result {
                        Err(error) => {
                            h.status = RunState::Incomplete;
                            status_line = error.clone();
                            h.error = Some(error);
                        }
                        Ok(mut outcome) => {
                            h.todo = std::mem::take(&mut outcome.for_later);
                            h.outcome.stop = outcome.stop;
                            h.outcome.for_later.clone_from(&h.todo);
                            h.outcome.unreadable_paths = outcome.unreadable_paths;
                            h.outcome.duplicates += outcome.duplicates;
                            let old = std::mem::take(&mut h.outcome);
                            h.outcome = Summary {
                                unreadable_paths: old.unreadable_paths,
                                duplicates: old.duplicates,
                                for_later: old.for_later,
                                stop: old.stop,
                                ..Summary::default()
                            };
                            for k in h.checks.values() {
                                h.outcome.record(*k);
                            }
                            h.status = match outcome.stop {
                                Some(Stop::Pause) => RunState::Paused,
                                Some(Stop::Cancel) => RunState::Cancelled,
                                _ if h.outcome.okay() => RunState::Complete,
                                _ => RunState::Incomplete,
                            };
                            status_line = if h.job.mode == Mode::Verify {
                                h.outcome.verify_text()
                            } else {
                                h.outcome.download_text()
                            };
                        }
                    }
                }
                self.append_log(status_line);
                self.rescan_at = Some(Instant::now());
                if let Some(id) = self.close_after.take() {
                    return window::close(id);
                }
            }
            Incoming::Scan(root, scan) => {
                self.rescanning = None;
                if self.base().as_ref() == Some(&root) {
                    match scan {
                        Ok(data) => self.inventory = Some(*data),
                        Err(e) => {
                            self.inventory = None;
                            self.notice = Some(format!("Could not read the selected drive: {e}"));
                        }
                    }
                }
            }
            Incoming::PickFolder(path) => {
                self.picking = false;
                if let Some(path) = path {
                    self.set_path(path.to_string_lossy().into_owned());
                }
            }
            Incoming::Update(result) => {
                self.update_busy = false;
                if self.updates_enabled {
                    match result {
                        Ok(newer) => {
                            self.update_message = newer.as_ref().map_or_else(
                                || "No newer stable release.".into(),
                                |tag| format!("A newer stable release is available: {tag}."),
                            );
                            self.new_release = newer;
                        }
                        Err(e) => self.update_message = e,
                    }
                }
            }
        }
        Task::none()
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                let mut tasks = Vec::new();
                while let Ok(event) = self.rx.try_recv() {
                    tasks.push(self.handle_worker(event));
                }
                if self.rescan_at.is_some_and(|t| t <= Instant::now()) {
                    self.scan();
                }
                tasks.push(self.drive_smoke());
                return Task::batch(tasks);
            }
            Message::Window(id) => {
                self.layout = Some(id);
                return window::size(id).map(Message::WindowSize);
            }
            Message::WindowSize(size) => self.width = size.width,
            Message::Navigate(page) => self.page = page,
            Message::Path(value) => self.set_path(value),
            Message::Browse => {
                if self.picking {
                    return Task::none();
                }
                self.picking = true;
                let sender = self.tx.clone();
                let root = self.base();
                #[cfg(any(windows, target_os = "macos"))]
                {
                    // RFD dispatches NS dialogs to the main thread on macOS.
                    let dialog = rfd::FileDialog::new().set_title("Choose your Syzygy library");
                    let selected = match root {
                        Some(path) if path.is_dir() => dialog.set_directory(path).pick_folder(),
                        _ => dialog.pick_folder(),
                    };
                    let _ = sender.send(Incoming::PickFolder(selected));
                }
                #[cfg(not(any(windows, target_os = "macos")))]
                {
                    std::thread::spawn(move || {
                        let mut cmd = std::process::Command::new("zenity");
                        cmd.args([
                            "--file-selection",
                            "--directory",
                            "--title=Choose your Syzygy library",
                        ]);
                        if let Some(path) = root.filter(|p| p.is_dir()) {
                            cmd.arg("--filename").arg(path);
                        }
                        let picked = cmd
                            .output()
                            .or_else(|_| {
                                std::process::Command::new("kdialog")
                                    .args(["--getexistingdirectory", "."])
                                    .output()
                            })
                            .ok()
                            .filter(|p| p.status.success())
                            .map(|p| PathBuf::from(String::from_utf8_lossy(&p.stdout).trim()));
                        let _ = sender.send(Incoming::PickFolder(picked));
                    });
                }
            }
            Message::Refresh => {
                self.results.clear();
                self.notice = None;
                self.rescan_at = Some(Instant::now());
            }
            Message::Generation(value) => {
                self.generation = value;
                self.page_index = 0;
            }
            Message::Format(value) => {
                self.kind = value;
                self.page_index = 0;
            }
            Message::Query(value) => {
                self.query = value;
                self.page_index = 0;
            }
            Message::OnlySelected(value) => {
                self.only_selected = value;
                self.page_index = 0;
            }
            Message::Toggle(name, on) => {
                if on {
                    self.selected.insert(name);
                } else {
                    self.selected.remove(name);
                }
                self.page_index = self
                    .page_index
                    .min(self.filter().len().saturating_sub(1) / PAGE_SIZE);
            }
            Message::SelectResults => {
                let shown: Vec<_> = self.filter().iter().map(|t| t.name).collect();
                self.selected.extend(shown);
            }
            Message::ClearResults => {
                self.selected.clear();
                self.only_selected = false;
                self.page_index = 0;
            }
            Message::PagePrevious => self.page_index = self.page_index.saturating_sub(1),
            Message::PageNext => {
                self.page_index =
                    (self.page_index + 1).min(self.filter().len().saturating_sub(1) / PAGE_SIZE)
            }
            Message::Mirror(value) if !self.busy() && self.confirm.is_none() => self.mirror = value,
            Message::Mirror(_) => {}
            Message::Awake(value) => self.awake = value,
            Message::Scale(value) => self.scale = value,
            Message::UpdatesEnabled(value) => {
                self.updates_enabled = value;
                if value {
                    self.check_update();
                } else {
                    self.new_release = None;
                    self.update_message = "Notifications disabled for this session.".into();
                }
            }
            Message::CheckUpdate => self.check_update(),
            Message::Copy(value) => return clipboard::write(value),
            Message::OpenReleases => {
                let mut command = if cfg!(target_os = "macos") {
                    std::process::Command::new("open")
                } else if cfg!(windows) {
                    let mut cmd = std::process::Command::new("explorer");
                    cmd.arg(syzygy_manager::RELEASES);
                    cmd
                } else {
                    std::process::Command::new("xdg-open")
                };
                if !cfg!(windows) {
                    command.arg(syzygy_manager::RELEASES);
                }
                if let Err(e) = command.spawn() {
                    self.notice = Some(format!("Could not open releases: {e}"));
                }
            }
            Message::Start(mode) if !self.busy() && !self.paused() => {
                if let Some(job) = self.make_job(mode) {
                    self.offer(job);
                }
            }
            Message::Start(_) => {}
            Message::Pause => {
                if let Some(smoke) = &self.smoke {
                    let _ = std::fs::write(
                        smoke.out.join("pause-requested.txt"),
                        "PAUSE
",
                    );
                }
                if let Some(h) = &mut self.history
                    && h.status == RunState::Running
                {
                    h.control.pause();
                    h.status = RunState::Pausing;
                }
            }
            Message::Resume => {
                if let Some(h) = &self.history
                    && h.status == RunState::Paused
                {
                    let mut job = h.job.clone();
                    job.tables.clone_from(&h.todo);
                    job.mirror = self.mirror;
                    job.awake = self.awake;
                    self.launch(job, true);
                }
            }
            Message::Cancel => {
                if let Some(h) = &mut self.history {
                    if h.status.busy() {
                        h.control.cancel();
                        h.status = RunState::Cancelling;
                    } else if h.status == RunState::Paused {
                        h.status = RunState::Cancelled;
                        h.outcome.stop = Some(Stop::Cancel);
                        self.append_log(
                            "Cancelled. Partial downloads remain safely on disk.".into(),
                        );
                    }
                }
            }
            Message::Retry => {
                if let Some(h) = &self.history
                    && !self.busy()
                    && !self.paused()
                {
                    let mut job = h.job.clone();
                    job.tables = if h.job.mode == Mode::Verify {
                        h.job.tables.clone()
                    } else {
                        h.retry_tables()
                    };
                    job.mirror = self.mirror;
                    job.awake = self.awake;
                    self.offer(job);
                }
            }
            Message::CloseRequested(id) => {
                if self.busy() {
                    if self.close_after.is_none() {
                        self.closing_prompt = Some(id);
                    }
                } else {
                    return window::close(id);
                }
            }
            Message::CloseStay => self.closing_prompt = None,
            Message::CloseConfirm => {
                if let Some(id) = self.closing_prompt.take() {
                    if self.busy() {
                        self.close_after = Some(id);
                        return self.update(Message::Cancel);
                    } else {
                        return window::close(id);
                    }
                }
            }
            Message::ConfirmText(value) => {
                if let Some(c) = &mut self.confirm {
                    c.text = value;
                }
            }
            Message::OverrideSpace(value) => {
                if let Some(c) = &mut self.confirm {
                    c.override_space = value;
                }
            }
            Message::ConfirmBack => self.confirm = None,
            Message::ConfirmStart => {
                if self.confirm.as_ref().is_some_and(Confirm::valid) {
                    let Confirm {
                        mut job,
                        bulk,
                        override_space,
                        ..
                    } = self.confirm.take().expect("checked above");
                    job.allow_large |= bulk;
                    job.allow_low_space |= override_space;
                    self.launch(job, false);
                }
            }
            Message::SmokeImage(shot) => {
                self.save_smoke_image(&shot);
            }
        }
        Task::none()
    }

    fn save_smoke_image(&mut self, shot: &window::Screenshot) {
        if let Some(s) = &mut self.smoke {
            let label = match s.step {
                1 => "library",
                3 => "transfers",
                8 => "settings",
                _ => return,
            };
            let pixels = &shot.rgba;
            let varied = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| (p[0], p[1], p[2]))
                .collect::<BTreeSet<_>>()
                .len()
                > 24;
            if shot.size.width < 600 || shot.size.height < 500 || !varied {
                Self::fail_smoke(&s.out, "GUI surface did not render a useful frame");
            }
            let image =
                std::fs::File::create(s.out.join(format!("{label}.png"))).and_then(|file| {
                    let mut e = png::Encoder::new(file, shot.size.width, shot.size.height);
                    e.set_color(png::ColorType::Rgba);
                    e.set_depth(png::BitDepth::Eight);
                    e.write_header()
                        .and_then(|mut w| w.write_image_data(pixels))
                        .map_err(std::io::Error::other)
                });
            if let Err(err) = image {
                Self::fail_smoke(&s.out, &err.to_string());
            }
            s.captured = true;
        }
    }

    fn fail_smoke(out: &Path, error: &str) -> ! {
        let _ = std::fs::write(out.join("FAILED.txt"), error);
        std::process::exit(1)
    }

    fn drive_smoke(&mut self) -> Task<Message> {
        let Some(s) = self.smoke.as_mut() else {
            return Task::none();
        };
        if s.began.elapsed() > Duration::from_secs(60) {
            Self::fail_smoke(
                &s.out,
                &format!(
                    "Native GUI smoke stalled at step {}; state: {:?}; log: {:?}",
                    s.step,
                    self.history
                        .as_ref()
                        .map(|h| (h.status, h.progress.as_ref().map(|p| p.stage))),
                    self.log
                ),
            );
        }
        let Some(id) = self.layout else {
            return Task::none();
        };
        let advance = |s: &mut Smoke| {
            s.step += 1;
            s.at = Instant::now();
            s.captured = false;
        };
        let capture = || window::screenshot(id).map(Message::SmokeImage);
        let waited = s.at.elapsed() > Duration::from_millis(350);
        match s.step {
            0 if self.inventory.is_some() && waited => {
                advance(s);
                self.query = "KQvK.rtb".into();
                self.mirror = Mirror::Sesse;
                self.selected.extend(["KQvK.rtbw", "KQvK.rtbz"]);
            }
            1 if !s.captured && waited => {
                s.at = Instant::now();
                return capture();
            }
            1 if s.captured => {
                advance(s);
                return Task::done(Message::Start(Mode::Download));
            }
            2 if self
                .history
                .as_ref()
                .and_then(|h| h.progress.as_ref())
                .is_some_and(|p| p.stage == Stage::Downloading) =>
            {
                advance(s);
                return Task::done(Message::Pause);
            }
            3 if self
                .history
                .as_ref()
                .is_some_and(|h| h.status == RunState::Paused)
                && !s.captured
                && waited =>
            {
                s.at = Instant::now();
                return capture();
            }
            3 if s.captured => {
                advance(s);
                return Task::done(Message::Resume);
            }
            4 if self
                .history
                .as_ref()
                .is_some_and(|h| h.status == RunState::Complete && h.outcome.installed == 2) =>
            {
                advance(s);
                return Task::done(Message::Start(Mode::Verify));
            }
            5 if self.history.as_ref().is_some_and(|h| {
                h.job.mode == Mode::Verify
                    && h.status == RunState::Complete
                    && h.outcome.verified == 2
            }) =>
            {
                advance(s);
                return Task::done(Message::Navigate(Page::Settings));
            }
            6 => {
                advance(s);
                return Task::done(Message::Scale(1.15));
            }
            7 if waited => {
                advance(s);
                return capture();
            }
            8 if s.captured => {
                if let Err(err) = std::fs::write(
                    s.out.join("PASS.txt"),
                    "Native window rendered Library, Transfers, and Settings. Real worker downloaded, paused, resumed, and verified WDL + DTZ. Scale switch rendered.\n",
                ) {
                    Self::fail_smoke(&s.out, &err.to_string());
                }
                advance(s);
                return window::close(id);
            }
            _ => {}
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desk() -> Desk {
        Desk::boot(Options {
            library: None,
            no_update: true,
            desktop_smoke: None,
        })
        .0
    }

    #[test]
    fn small_job_requires_path_and_files() {
        let mut d = desk();
        assert!(d.make_job(Mode::Download).is_none());
        let _ = d.update(Message::Path("library".into()));
        let _ = d.update(Message::Start(Mode::Download));
        assert!(d.confirm.is_none() && d.history.is_none());
        let _ = d.update(Message::Query("KQvK.rtb".into()));
        let _ = d.update(Message::SelectResults);
        assert_eq!(d.make_job(Mode::Verify).unwrap().tables.len(), 2);
    }

    #[test]
    fn bulk_and_low_space_are_separate_consent_checks() {
        let mut d = desk();
        let _ = d.update(Message::Path("library".into()));
        d.inventory = Some(Inventory::default());
        let _ = d.update(Message::Generation(Generation::Seven));
        let _ = d.update(Message::SelectResults);
        let _ = d.update(Message::Start(Mode::Download));
        let confirmation = d.confirm.as_ref().unwrap();
        assert!(confirmation.bulk && confirmation.space.is_some() && !confirmation.valid());
        let _ = d.update(Message::ConfirmText("DOWNLOAD".into()));
        assert!(!d.confirm.as_ref().unwrap().valid());
        let _ = d.update(Message::OverrideSpace(true));
        assert!(d.confirm.as_ref().unwrap().valid());
        let _ = d.update(Message::ConfirmBack);
        assert!(d.history.is_none());
    }
}
