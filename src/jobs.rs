//! Shared queue execution model. Workers never drive the UI or prompt for consent.
use crate::LARGE_DOWNLOAD;
use crate::catalog::{Mirror, Table};
use crate::platform::Awake;
use crate::storage::{self, LibraryLock};
use crate::transfer::{self, Client, Control, Outcome, Stage, Stop, Update};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Mode {
    Download,
    Verify,
    Repair,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Download => "Download",
            Self::Verify => "Verify",
            Self::Repair => "Repair",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Job {
    pub mode: Mode,
    pub root: PathBuf,
    pub tables: Vec<Table>,
    pub mirror: Mirror,
    pub awake: bool,
    pub allow_large: bool,
    pub allow_low_space: bool,
}

impl Job {
    pub fn total_bytes(&self) -> u64 {
        self.tables.iter().map(|t| t.size).sum()
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum ResultKind {
    Installed,
    Verified,
    Missing,
    Partial,
    Invalid,
    Unreadable,
    Failed,
}

impl ResultKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Installed => "Installed",
            Self::Verified => "Verified",
            Self::Missing => "Missing",
            Self::Partial => "Partial",
            Self::Invalid => "Invalid",
            Self::Unreadable => "Unchecked",
            Self::Failed => "Failed",
        }
    }

    pub fn good(self) -> bool {
        matches!(self, Self::Installed | Self::Verified)
    }
}

#[derive(Debug, Clone)]
pub struct Progress {
    pub name: &'static str,
    pub stage: Stage,
    pub done: u64,
    pub total: u64,
    pub current: usize,
    pub files: usize,
    pub speed: Option<f64>,
    pub file_eta: Option<f64>,
    pub queue_eta: Option<f64>,
}

#[derive(Debug, Clone)]
pub enum Event {
    Log(String),
    Status(&'static str, ResultKind, String),
    Progress(Progress),
}

#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub installed: usize,
    pub verified: usize,
    pub missing: usize,
    pub partial: usize,
    pub invalid: usize,
    pub unchecked_files: usize,
    pub unreadable_paths: usize,
    pub duplicates: usize,
    pub failed: usize,
    pub for_later: Vec<Table>,
    pub stop: Option<Stop>,
}

impl Summary {
    pub fn okay(&self) -> bool {
        self.failed
            + self.missing
            + self.partial
            + self.invalid
            + self.unchecked_files
            + self.unreadable_paths
            + self.for_later.len()
            == 0
            && self.stop.is_none()
    }

    pub fn record(&mut self, kind: ResultKind) {
        *match kind {
            ResultKind::Installed => &mut self.installed,
            ResultKind::Verified => &mut self.verified,
            ResultKind::Missing => &mut self.missing,
            ResultKind::Partial => &mut self.partial,
            ResultKind::Invalid => &mut self.invalid,
            ResultKind::Unreadable => &mut self.unchecked_files,
            ResultKind::Failed => &mut self.failed,
        } += 1;
    }

    pub fn download_text(&self) -> String {
        format!(
            "Installed: {} | Already verified: {} | Failed: {} | Not attempted: {}",
            self.installed,
            self.verified,
            self.failed,
            self.for_later.len()
        )
    }

    pub fn verify_text(&self) -> String {
        format!(
            "Verified: {} | Missing: {} | Partial: {} | Invalid: {} | Unchecked: {} | Duplicate copies: {} | Not attempted: {}",
            self.verified,
            self.missing,
            self.partial,
            self.invalid,
            self.unchecked_files + self.unreadable_paths,
            self.duplicates,
            self.for_later.len()
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("No files are selected.")]
    Empty,
    #[error("The folder path cannot be blank.")]
    BlankPath,
    #[error("Bulk download safety: {0}")]
    Large(String),
    #[error("Not enough disk space: {needed} additional bytes needed; {free} bytes free.")]
    Space { needed: u64, free: u64 },
    #[error("{0}")]
    Io(#[from] io::Error),
}

pub fn needs_bulk_confirmation(job: &Job) -> bool {
    job.mode != Mode::Verify && job.total_bytes() >= LARGE_DOWNLOAD
}

pub fn run(
    job: &Job,
    control: &Control,
    client: &Client,
    report: impl FnMut(Event),
) -> Result<Summary, Error> {
    if job.tables.is_empty() {
        return Err(Error::Empty);
    }
    if job.root.as_os_str().is_empty() {
        return Err(Error::BlankPath);
    }
    if needs_bulk_confirmation(job) && !job.allow_large {
        return Err(Error::Large(
            "This selection is at least 1 TiB. Explicitly confirm before starting.".into(),
        ));
    }
    if job.mode == Mode::Verify {
        verify(job, control, report)
    } else {
        download(job, control, client, report)
    }
}

fn verify(job: &Job, control: &Control, mut report: impl FnMut(Event)) -> Result<Summary, Error> {
    if !job.root.is_dir() {
        return Err(io::Error::other(format!(
            "Library is not an accessible directory: {}",
            job.root.display()
        ))
        .into());
    }
    report(Event::Log(
        "Scanning the library. Checks are offline and never modify files.".into(),
    ));
    let mut summary = Summary::default();
    let mut issues = Vec::new();
    let mut locations: BTreeMap<String, Vec<(PathBuf, bool)>> = BTreeMap::new();
    let wanted: BTreeSet<_> = job.tables.iter().map(|t| t.name).collect();
    storage::read_tree(
        &job.root,
        |path, safe| {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                let plain = name.strip_suffix(".part").unwrap_or(name);
                if wanted.contains(plain) {
                    locations
                        .entry(name.to_owned())
                        .or_default()
                        .push((path.to_owned(), safe));
                }
            }
        },
        |err| issues.push(err),
        || control.state() != Stop::Running,
    );
    for err in issues {
        summary.unreadable_paths += 1;
        report(Event::Log(format!("Unchecked path: {err}")));
    }
    for (i, t) in job.tables.iter().enumerate() {
        if let Err(transfer::Error::Stopped(s)) = control.check() {
            summary.stop = Some(s);
            summary.for_later = job.tables[i..].to_vec();
            break;
        }
        let mut copies = locations.remove(t.name).unwrap_or_default();
        copies.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let parts = locations
            .remove(&format!("{}.part", t.name))
            .unwrap_or_default();
        let kind;
        let mut details = Vec::new();
        if copies.is_empty() {
            if parts.iter().any(|(_, safe)| *safe) {
                kind = ResultKind::Partial;
                details.push(".part exists, table is not installed.".into());
            } else if !parts.is_empty() {
                kind = ResultKind::Unreadable;
                details.push("The partial path is not a regular file.".into());
            } else {
                kind = ResultKind::Missing;
                details.push("No installed copy found.".into());
            }
        } else {
            if copies.len() > 1 {
                summary.duplicates += copies.len() - 1;
                report(Event::Log(format!(
                    "{}: {} copies found; checking each.",
                    t.name,
                    copies.len()
                )));
            }
            let mut saw_invalid = false;
            let mut saw_unchecked = false;
            for (p, readable) in copies {
                if !readable {
                    saw_unchecked = true;
                    details.push(format!("Skipped non-regular path {}", p.display()));
                    continue;
                }
                let verdict = transfer::checked(&p, t, control, &mut |u| match u {
                    Update::Progress {
                        stage,
                        done,
                        total,
                        speed: _,
                    } => report(Event::Progress(Progress {
                        name: t.name,
                        current: i + 1,
                        files: job.tables.len(),
                        stage,
                        done,
                        total,
                        speed: None,
                        file_eta: None,
                        queue_eta: None,
                    })),
                    Update::Retry(_) => {}
                });
                match verdict {
                    Ok(true) => {}
                    Ok(false) => {
                        saw_invalid = true;
                        details.push(format!(
                            "Byte count, header or SHA-256 mismatch: {}",
                            p.display()
                        ));
                    }
                    Err(transfer::Error::Stopped(s)) => {
                        summary.stop = Some(s);
                        summary.for_later = job.tables[i..].to_vec();
                        return Ok(summary);
                    }
                    Err(e) => {
                        saw_unchecked = true;
                        details.push(format!("Could not read {}: {e}", p.display()));
                    }
                }
            }
            kind = if saw_unchecked {
                ResultKind::Unreadable
            } else if saw_invalid {
                ResultKind::Invalid
            } else {
                ResultKind::Verified
            };
            if kind.good() {
                details.push("SHA-256 and length match.".into());
            }
        }
        summary.record(kind);
        report(Event::Status(t.name, kind, details.join("; ")));
    }
    Ok(summary)
}

fn download(
    job: &Job,
    control: &Control,
    client: &Client,
    mut report: impl FnMut(Event),
) -> Result<Summary, Error> {
    let estimate = storage::inspect(&job.root, &job.tables)?;
    if estimate.needed > estimate.free && !job.allow_low_space {
        return Err(Error::Space {
            needed: estimate.needed,
            free: estimate.free,
        });
    }
    report(Event::Log(format!(
        "{} selected. {} byte selection; estimated {} additional bytes; {} bytes free.",
        job.tables.len(),
        job.total_bytes(),
        estimate.needed,
        estimate.free
    )));
    let _lock = LibraryLock::acquire(&job.root)?;
    let awake = Awake::acquire(job.awake);
    report(Event::Log(format!("Sleep prevention: {}.", awake.status)));
    if job.mirror == Mirror::Sesse {
        report(Event::Log(
            "Sesse uses HTTP. All files still require the pinned Lichess SHA-256.".into(),
        ));
    }
    if job.mode == Mode::Repair {
        report(Event::Log("Repair installs verified replacements in the managed Syzygy folders; does not delete copies elsewhere.".into()));
    }
    let mut summary = Summary::default();
    let mut remaining = estimate.needed;
    let mut streak = 0;
    for (i, t) in job.tables.iter().enumerate() {
        if let Err(transfer::Error::Stopped(s)) = control.check() {
            summary.stop = Some(s);
            summary.for_later = job.tables[i..].to_vec();
            break;
        }
        remaining = remaining.saturating_sub(*estimate.remaining.get(t.name).unwrap_or(&t.size));
        let event = |update| match update {
            Update::Retry(reason) => {
                report(Event::Progress(Progress {
                    name: t.name,
                    current: i + 1,
                    files: job.tables.len(),
                    stage: Stage::Retrying,
                    done: 0,
                    total: t.size,
                    speed: None,
                    file_eta: None,
                    queue_eta: None,
                }));
                report(Event::Log(format!("{}: {reason}", t.name)));
            }
            Update::Progress {
                stage,
                done,
                total,
                speed,
            } => {
                let left = total.saturating_sub(done);
                report(Event::Progress(Progress {
                    name: t.name,
                    current: i + 1,
                    files: job.tables.len(),
                    stage,
                    done,
                    total,
                    speed,
                    file_eta: speed.map(|s| left as f64 / s),
                    queue_eta: speed.map(|s| (remaining + left) as f64 / s),
                }));
            }
        };
        match client.fetch(&job.root, t, job.mirror, control, event) {
            Ok(outcome) => {
                streak = 0;
                let (kind, message) = if outcome == Outcome::Installed {
                    (
                        ResultKind::Installed,
                        "Installed after SHA-256 verification.",
                    )
                } else {
                    (
                        ResultKind::Verified,
                        "Existing file passed SHA-256 verification.",
                    )
                };
                summary.record(kind);
                report(Event::Status(t.name, kind, message.into()));
            }
            Err(transfer::Error::Stopped(s)) => {
                summary.stop = Some(s);
                summary.for_later = job.tables[i..].to_vec();
                break;
            }
            Err(e) => {
                streak += 1;
                summary.record(ResultKind::Failed);
                report(Event::Status(t.name, ResultKind::Failed, e.to_string()));
                if streak >= 3 && i + 1 < job.tables.len() {
                    report(Event::Log("Stopped after three consecutive failures. Check storage or switch mirrors.".into()));
                    summary.for_later = job.tables[i + 1..].to_vec();
                    break;
                }
            }
        }
    }
    Ok(summary)
}
