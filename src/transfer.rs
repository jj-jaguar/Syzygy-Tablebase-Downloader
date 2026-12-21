//! Strict HTTP range handling and atomic installation. Existing bytes are untrusted.
use crate::VERSION;
use crate::catalog::{Mirror, Table};
use crate::storage::{self, Paths};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

const CHUNK: usize = 256 * 1024;
const ATTEMPTS: u8 = 3;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[repr(u8)]
pub enum Stop {
    Running,
    Pause,
    Cancel,
}

#[derive(Clone, Debug, Default)]
pub struct Control(Arc<AtomicU8>);

impl Control {
    pub fn pause(&self) {
        let _ = self
            .0
            .compare_exchange(0, Stop::Pause as u8, Ordering::SeqCst, Ordering::SeqCst);
    }

    pub fn cancel(&self) {
        self.0.store(Stop::Cancel as u8, Ordering::SeqCst);
    }

    pub fn state(&self) -> Stop {
        match self.0.load(Ordering::SeqCst) {
            0 => Stop::Running,
            1 => Stop::Pause,
            _ => Stop::Cancel,
        }
    }

    pub fn check(&self) -> Result<(), Error> {
        match self.state() {
            Stop::Running => Ok(()),
            x => Err(Error::Stopped(x)),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Transfer interrupted: {0:?}")]
    Stopped(Stop),
    #[error("{0}")]
    Disk(#[from] io::Error),
    #[error("{message}")]
    Remote {
        message: String,
        retry: bool,
        restart: bool,
    },
}

impl Error {
    fn remote(message: impl Into<String>, retry: bool, restart: bool) -> Self {
        Self::Remote {
            message: message.into(),
            retry,
            restart,
        }
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Stage {
    Checking,
    Downloading,
    Retrying,
}

#[derive(Debug, Clone)]
pub enum Update {
    Progress {
        stage: Stage,
        done: u64,
        total: u64,
        speed: Option<f64>,
    },
    Retry(String),
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Outcome {
    Installed,
    AlreadyVerified,
}

/// Per-file moving average, inspired by piano-miles' PR #1. Monotonic, and excludes old bytes.
#[derive(Debug)]
pub struct Rate {
    last_n: u64,
    last_time: Instant,
    speed: Option<f64>,
}

impl Rate {
    pub fn new(offset: u64, now: Instant) -> Self {
        Self {
            last_n: offset,
            last_time: now,
            speed: None,
        }
    }

    pub fn sample(&mut self, done: u64, now: Instant) -> Option<f64> {
        if let Some(elapsed) = now.checked_duration_since(self.last_time)
            && !elapsed.is_zero()
            && done > self.last_n
        {
            let instantaneous = ((done - self.last_n) as f64) / elapsed.as_secs_f64();
            self.speed = Some(
                self.speed
                    .map_or(instantaneous, |s| s * 0.8 + instantaneous * 0.2),
            );
            self.last_n = done;
            self.last_time = now;
        }
        self.speed
    }

    fn elapsed(&self) -> Duration {
        self.last_time.elapsed()
    }
}

#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
    pub retry_delay: Duration,
}

impl Default for Client {
    fn default() -> Self {
        Self {
            agent: ureq::AgentBuilder::new()
                .user_agent(&format!("SyzygyManager/{VERSION}"))
                .timeout_connect(Duration::from_secs(8))
                .timeout_read(Duration::from_secs(10))
                .timeout_write(Duration::from_secs(10))
                // Published mirrors have canonical paths; do not follow a transfer
                // redirect across hosts or from an encrypted to a plaintext connection.
                .redirects(0)
                .build(),
            retry_delay: Duration::from_secs(1),
        }
    }
}

impl Client {
    pub fn with_agent(agent: ureq::Agent) -> Self {
        Self {
            agent,
            retry_delay: Duration::ZERO,
        }
    }

    fn open(&self, t: &Table, mirror: Mirror, offset: u64) -> Result<ureq::Response, Error> {
        let url = t.url(mirror);
        let mut req = self.agent.get(&url).set("Accept-Encoding", "identity");
        if offset != 0 {
            req = req.set("Range", &format!("bytes={offset}-"));
        }
        match req.call() {
            Ok(r) => Ok(r),
            Err(ureq::Error::Status(code, _)) => {
                let retry = matches!(code, 408 | 416 | 425 | 429 | 500..=599);
                Err(Error::remote(
                    format!("Mirror returned HTTP {code}."),
                    retry,
                    code == 416,
                ))
            }
            Err(ureq::Error::Transport(e)) => {
                let message = e
                    .message()
                    .map_or_else(|| e.kind().to_string(), str::to_owned);
                Err(Error::remote(
                    format!("Network connection failed: {message}"),
                    true,
                    false,
                ))
            }
        }
    }

    fn transfer(
        &self,
        spec: (&Table, Mirror),
        part: &Path,
        mut offset: u64,
        control: &Control,
        report: &mut impl FnMut(Update),
    ) -> Result<(), Error> {
        let (t, mirror) = spec;
        control.check()?;
        let r = self.open(t, mirror, offset)?;
        control.check()?;
        if r.header("Content-Encoding")
            .is_some_and(|x| !x.eq_ignore_ascii_case("identity"))
        {
            return Err(Error::remote(
                "Unexpected Content-Encoding. No bytes appended.",
                false,
                false,
            ));
        }
        match r.status() {
            206 if offset > 0
                && r.header("Content-Range").is_some_and(|v| {
                    v.eq_ignore_ascii_case(&format!("bytes {offset}-{}/{}", t.size - 1, t.size))
                }) => {}
            206 => {
                return Err(Error::remote(
                    "Incorrect Content-Range. No bytes appended.",
                    true,
                    true,
                ));
            }
            200 if r.header("Content-Range").is_none() => offset = 0,
            status => {
                return Err(Error::remote(
                    format!("Unexpected HTTP response: {status}."),
                    true,
                    true,
                ));
            }
        }
        if r.header("Content-Length")
            .is_some_and(|v| v.parse::<u64>().ok() != Some(t.size - offset))
        {
            return Err(Error::remote(
                "HTTP length does not match the catalog.",
                true,
                true,
            ));
        }
        let current = storage::regular(part, true)?;
        if offset != 0 && current != Some(offset) {
            return Err(io::Error::other("Partial changed while preparing this transfer.").into());
        }
        let mut f = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(current.is_none())
            .open(part)?;
        #[cfg(windows)]
        {
            use std::mem::MaybeUninit;
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Storage::FileSystem::GetFileInformationByHandle;
            let mut info = MaybeUninit::uninit();
            let ok =
                unsafe { GetFileInformationByHandle(f.as_raw_handle().cast(), info.as_mut_ptr()) };
            if ok == 0 {
                return Err(io::Error::last_os_error().into());
            }
            if unsafe { info.assume_init() }.nNumberOfLinks != 1 {
                return Err(
                    io::Error::other("Refusing to overwrite a linked partial file.").into(),
                );
            }
        }
        f.seek(SeekFrom::Start(offset))?;
        let mut data = r.into_reader();
        let mut done = offset;
        let mut buffer = vec![0; CHUNK];
        let mut rate = Rate::new(offset, Instant::now());
        report(Update::Progress {
            stage: Stage::Downloading,
            done,
            total: t.size,
            speed: None,
        });
        loop {
            if let Err(e) = control.check() {
                f.sync_data()?;
                return Err(e);
            }
            let n = match data.read(&mut buffer) {
                Ok(n) => n,
                Err(e) => {
                    control.check()?;
                    f.sync_data()?;
                    return Err(Error::remote(
                        format!("Interrupted response: {e}"),
                        true,
                        false,
                    ));
                }
            };
            if n == 0 {
                break;
            }
            if n as u64 > t.size - done {
                return Err(Error::remote(
                    "Response exceeds the catalog size.",
                    true,
                    true,
                ));
            }
            let magic = t.kind.magic();
            let start = (done.min(4)) as usize;
            let n_magic = (4 - start).min(n);
            if buffer[..n_magic] != magic[start..start + n_magic] {
                return Err(Error::remote(
                    "Unexpected table header. Not installed.",
                    true,
                    true,
                ));
            }
            f.write_all(&buffer[..n])?;
            done += n as u64;
            if rate.elapsed() >= Duration::from_millis(300) || done == t.size {
                let speed = rate.sample(done, Instant::now());
                report(Update::Progress {
                    stage: Stage::Downloading,
                    done,
                    total: t.size,
                    speed,
                });
            }
        }
        if done != t.size {
            f.sync_data()?;
            return Err(Error::remote(
                format!("Short response ({done}/{} bytes); kept .part.", t.size),
                true,
                false,
            ));
        }
        f.set_len(done)?;
        f.sync_all()?;
        control.check()?;
        Ok(())
    }

    pub fn fetch(
        &self,
        base: &Path,
        t: &Table,
        mirror: Mirror,
        control: &Control,
        mut report: impl FnMut(Update),
    ) -> Result<Outcome, Error> {
        control.check()?;
        let path = Paths::new(base, t);
        if !storage::normal_directory(&path.directory)? {
            fs::create_dir_all(&path.directory)?;
        }
        storage::normal_directory(&path.directory)?;
        let n = storage::regular(&path.final_file, false)?;
        if n == Some(t.size) && checked(&path.final_file, t, control, &mut report)? {
            return Ok(Outcome::AlreadyVerified);
        }
        if storage::regular(&path.partial, true)?.is_none()
            && n.is_some_and(|x| x > 0 && x < t.size)
            && storage::prefix_matches(&path.final_file, t)?
        {
            storage::regular(&path.final_file, true)?;
            fs::rename(&path.final_file, &path.partial)?;
        }
        let mut restart = false;
        for attempt in 1..=ATTEMPTS {
            control.check()?;
            let n = storage::regular(&path.partial, true)?.unwrap_or(0);
            if !restart && n == t.size && checked(&path.partial, t, control, &mut report)? {
                control.check()?;
                fs::rename(&path.partial, &path.final_file)?;
                return Ok(Outcome::Installed);
            }
            let offset =
                if !restart && n > 0 && n < t.size && storage::prefix_matches(&path.partial, t)? {
                    n
                } else {
                    0
                };
            let next = self
                .transfer((t, mirror), &path.partial, offset, control, &mut report)
                .and_then(|_| {
                    if checked(&path.partial, t, control, &mut report)? {
                        control.check()?;
                        fs::rename(&path.partial, &path.final_file)?;
                        Ok(Outcome::Installed)
                    } else {
                        Err(Error::remote(
                            "SHA-256, header or size mismatch. Not installed.",
                            true,
                            true,
                        ))
                    }
                });
            match next {
                Err(Error::Remote {
                    message,
                    retry: true,
                    restart: from_zero,
                }) if attempt < ATTEMPTS => {
                    report(Update::Retry(format!(
                        "{message} Retry {}/{}{}",
                        attempt + 1,
                        ATTEMPTS,
                        if from_zero { " from byte zero." } else { "." }
                    )));
                    restart = from_zero;
                    let delay = self.retry_delay * (1 << (attempt - 1));
                    let start = Instant::now();
                    while start.elapsed() < delay {
                        control.check()?;
                        std::thread::sleep(
                            (delay - start.elapsed().min(delay)).min(Duration::from_millis(50)),
                        );
                    }
                }
                other => {
                    control.check()?;
                    return other;
                }
            }
        }
        unreachable!("retry loop returns after exactly ATTEMPTS")
    }
}

pub fn checked(
    path: &Path,
    t: &Table,
    control: &Control,
    report: &mut impl FnMut(Update),
) -> Result<bool, Error> {
    control.check()?;
    let mut stamp = Instant::now();
    report(Update::Progress {
        stage: Stage::Checking,
        done: 0,
        total: t.size,
        speed: None,
    });
    let r = storage::checked_file(path, t, |done| {
        if control.state() != Stop::Running {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "Stopped"));
        }
        if stamp.elapsed() >= Duration::from_millis(400) || done == t.size {
            report(Update::Progress {
                stage: Stage::Checking,
                done,
                total: t.size,
                speed: None,
            });
            stamp = Instant::now();
        }
        Ok(())
    });
    control.check()?;
    Ok(r?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn smoothed_rate_excludes_existing_bytes() {
        let start = Instant::now();
        let mut rate = Rate::new(500, start);
        assert_eq!(rate.sample(500, start + Duration::from_secs(1)), None);
        assert_eq!(rate.sample(520, start + Duration::from_secs(2)), Some(10.));
        assert_eq!(rate.sample(540, start + Duration::from_secs(3)), Some(12.));
    }

    #[test]
    fn explicit_cancel_wins_pause() {
        let c = Control::default();
        c.pause();
        assert_eq!(c.state(), Stop::Pause);
        c.cancel();
        c.pause();
        assert_eq!(c.state(), Stop::Cancel);
    }
}
