use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use syzygy_manager::catalog::{self, Generation, Kind, Mirror, Table};
use syzygy_manager::jobs::{self, Job, Mode, ResultKind};
use syzygy_manager::storage::{self, Paths};
use syzygy_manager::transfer::{self, Client, Control, Outcome, Stop, Update};

fn fixture() -> BTreeMap<String, Vec<u8>> {
    let source: BTreeMap<String, String> =
        serde_json::from_str(include_str!("fixtures/kqvk.json")).unwrap();
    source
        .into_iter()
        .map(|(k, v)| (k, STANDARD.decode(v).unwrap()))
        .collect()
}

fn rows() -> Vec<Table> {
    catalog::selected(
        catalog::bundled().unwrap(),
        Generation::Small,
        Kind::Both,
        Some("KQvK"),
    )
}

#[derive(Clone, Copy, Debug)]
enum Reply {
    Normal,
    IgnoreRange,
    BadRange,
    WrongLength,
    Corrupt,
    Short,
    Http(u16),
}

type Requests = Arc<Mutex<Vec<(String, Option<usize>)>>>;

struct Proxy {
    url: String,
    stop: Arc<AtomicBool>,
    requests: Requests,
    join: Option<std::thread::JoinHandle<()>>,
}

impl Proxy {
    fn new(replies: impl IntoIterator<Item = Reply>) -> Self {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let address = server.local_addr().unwrap();
        let url = format!("http://{address}");
        let mut replies: VecDeque<_> = replies.into_iter().collect();
        let requests = Requests::default();
        let seen = requests.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let halt = stop.clone();
        let files = fixture();
        let join = std::thread::spawn(move || {
            while !halt.load(Ordering::Acquire) {
                match server.accept() {
                    Ok((socket, peer)) => {
                        if let Err(error) = Self::handle(socket, &files, &mut replies, &seen) {
                            // A reset or timeout belongs to this connection, not the listener.
                            eprintln!("loopback HTTP fixture connection {peer}: {error}");
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2))
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(error) => {
                        eprintln!("loopback HTTP fixture accept: {error}");
                        break;
                    }
                }
            }
        });
        Self {
            url,
            stop,
            requests,
            join: Some(join),
        }
    }

    fn handle(
        mut s: TcpStream,
        files: &BTreeMap<String, Vec<u8>>,
        schedule: &mut VecDeque<Reply>,
        seen: &Requests,
    ) -> std::io::Result<()> {
        // Winsock can inherit nonblocking mode from the listener; Linux does not.
        // This handler uses blocking reads with timeouts on either platform.
        s.set_nonblocking(false)?;
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        s.set_write_timeout(Some(Duration::from_secs(3)))?;
        let mut headers = BufReader::new(&s);
        let mut line = String::new();
        if headers.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let url = line.split_whitespace().nth(1).unwrap_or_default();
        let name = url.rsplit('/').next().unwrap_or("").to_owned();
        let mut range = None;
        loop {
            line.clear();
            if headers.read_line(&mut line)? == 0 {
                return Ok(());
            }
            if line.trim().is_empty() {
                break;
            }
            if let Some((header, value)) = line.trim().split_once(':')
                && header.eq_ignore_ascii_case("range")
            {
                range = value
                    .trim()
                    .strip_prefix("bytes=")
                    .and_then(|v| v.strip_suffix('-'))
                    .and_then(|v| v.parse::<usize>().ok());
            }
        }
        seen.lock().unwrap().push((name.clone(), range));
        let response = schedule.pop_front().unwrap_or(Reply::Normal);
        if let Reply::Http(code) = response {
            write!(
                s,
                "HTTP/1.1 {code} Test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )?;
            return Ok(());
        }
        let Some(file) = files.get(&name) else {
            write!(
                s,
                "HTTP/1.1 404 Missing\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )?;
            return Ok(());
        };
        let offset = range.filter(|_| !matches!(response, Reply::IgnoreRange));
        let mut data = file[offset.unwrap_or(0)..].to_vec();
        let content_length = data.len();
        if matches!(response, Reply::Corrupt) {
            *data.last_mut().unwrap() ^= 1;
        }
        if matches!(response, Reply::Short) {
            data.truncate(std::cmp::min(23, data.len()));
        }
        if let Some(n) = offset {
            let from = if matches!(response, Reply::BadRange) {
                n - 1
            } else {
                n
            };
            write!(
                s,
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{}\r\n",
                file.len() - 1,
                file.len()
            )?;
        } else {
            write!(s, "HTTP/1.1 200 OK\r\n")?;
        }
        write!(
            s,
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            content_length + usize::from(matches!(response, Reply::WrongLength))
        )?;
        // A client should close a bad response immediately; a reset is acceptable here.
        let _ = s.write_all(&data);
        Ok(())
    }

    fn cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_syzygy"))
            .args(args)
            .env("ALL_PROXY", &self.url)
            .env("http_proxy", &self.url)
            .env("HTTP_PROXY", &self.url)
            .env("https_proxy", &self.url)
            .env("HTTPS_PROXY", &self.url)
            .output()
            .unwrap()
    }

    fn client(&self) -> Client {
        Client::with_agent(
            ureq::AgentBuilder::new()
                .proxy(ureq::Proxy::new(&self.url).unwrap())
                .timeout_read(Duration::from_secs(3))
                .redirects(0)
                .build(),
        )
    }

    fn requests(&self) -> Vec<(String, Option<usize>)> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.join.take().unwrap().join();
    }
}

fn output(output: Output, code: i32) -> String {
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(code), "{text}");
    text
}

#[test]
fn fixture_waits_for_request_on_nonblocking_accepted_socket() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (ready, accepted) = mpsc::sync_channel(0);
    let worker = std::thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        // Recreate the accepted-socket mode seen on Windows even when running on Linux.
        socket.set_nonblocking(true).unwrap();
        ready.send(()).unwrap();
        Proxy::handle(
            socket,
            &fixture(),
            &mut VecDeque::new(),
            &Requests::default(),
        )
    });
    let mut client = TcpStream::connect_timeout(&address, Duration::from_secs(3)).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    accepted.recv_timeout(Duration::from_secs(3)).unwrap();
    // TCP may connect before the client process writes a request; don't race the handler here.
    std::thread::sleep(Duration::from_millis(100));
    client.write_all(
        b"GET http://tablebase.sesse.net/syzygy/3-4-5/KQvK.rtbw HTTP/1.1\r\nHost: tablebase.sesse.net\r\n\r\n",
    ).unwrap();
    let mut response = Vec::new();
    client.read_to_end(&mut response).unwrap();
    worker.join().unwrap().unwrap();
    assert!(response.starts_with(b"HTTP/1.1 200 OK\r\n"));
    assert!(response.ends_with(&fixture()["KQvK.rtbw"]));
}

#[test]
fn actual_cli_download_resume_verify_and_skip_without_network() {
    let p = Proxy::new([]);
    let d = tempfile::tempdir().unwrap();
    let dest = d.path().join("chess library with spaces");
    let path = dest.to_str().unwrap();
    let data = fixture();
    let ts = rows();
    let wdl = Paths::new(&dest, &ts[0]);
    fs::create_dir_all(&wdl.directory).unwrap();
    fs::write(&wdl.final_file, &data[ts[0].name][..41]).unwrap();
    let run = |op| {
        p.cli(&[
            op,
            "--path",
            path,
            "--pieces",
            "345",
            "--material",
            "KQvK",
            "--mirror",
            "sesse",
        ])
    };
    assert!(output(run("download"), 0).contains("Installed: 2"));
    assert_eq!(
        p.requests(),
        vec![("KQvK.rtbw".into(), Some(41)), ("KQvK.rtbz".into(), None)]
    );
    assert!(!wdl.partial.exists());
    assert_eq!(fs::read(wdl.final_file).unwrap(), data["KQvK.rtbw"]);
    assert!(output(run("download"), 0).contains("Already verified: 2"));
    assert!(
        output(p.cli(&["verify", "--path", path, "--material", "kqvk"]), 0).contains("Verified: 2")
    );
    assert_eq!(p.requests().len(), 2);
    let status = output(p.cli(&["space", "--path", path, "--material", "KQvK"]), 0);
    assert!(status.contains("0 bytes estimated"));
    assert_eq!(p.requests().len(), 2);
}

#[test]
fn actual_cli_protects_bulk_before_creating_directory() {
    let p = Proxy::new([]);
    let d = tempfile::tempdir().unwrap();
    let dest = d.path().join("new library");
    let text = output(
        p.cli(&[
            "download",
            "--path",
            dest.to_str().unwrap(),
            "--pieces",
            "7",
        ]),
        1,
    );
    assert!(text.contains("at least 1 TiB") && text.contains("--yes"));
    assert!(!dest.exists() && p.requests().is_empty());
    assert!(
        output(p.cli(&["catalog", "--list", "--material", "KQvK"]), 0)
            .contains("2 files | 5664 bytes")
    );
    assert!(output(p.cli(&["--version"]), 0).contains("2.0.0"));
    assert!(output(p.cli(&["catalog", "--pieces", "8"]), 2).contains("invalid value"));
}

#[test]
fn wrong_range_falls_back_to_full_get_then_atomic_publish() {
    let p = Proxy::new([Reply::BadRange, Reply::Normal]);
    let d = tempfile::tempdir().unwrap();
    let t = &rows()[0];
    let path = Paths::new(d.path(), t);
    fs::create_dir_all(&path.directory).unwrap();
    fs::write(&path.partial, &fixture()[t.name][..27]).unwrap();
    let mut notes = Vec::new();
    let outcome = p
        .client()
        .fetch(d.path(), t, Mirror::Sesse, &Control::default(), |u| {
            notes.push(u)
        })
        .unwrap();
    assert_eq!(outcome, Outcome::Installed);
    assert_eq!(
        p.requests().iter().map(|r| r.1).collect::<Vec<_>>(),
        vec![Some(27), None]
    );
    assert!(
        notes
            .iter()
            .any(|u| matches!(u, Update::Retry(r) if r.contains("from byte zero")))
    );
    assert!(!path.partial.exists());
    assert_eq!(fs::read(path.final_file).unwrap(), fixture()[t.name]);
}

#[test]
fn ignore_range_falls_back_safely() {
    let p = Proxy::new([Reply::IgnoreRange]);
    let d = tempfile::tempdir().unwrap();
    let t = &rows()[0];
    let path = Paths::new(d.path(), t);
    fs::create_dir_all(&path.directory).unwrap();
    fs::write(&path.partial, &fixture()[t.name][..27]).unwrap();
    assert_eq!(
        p.client()
            .fetch(d.path(), t, Mirror::Sesse, &Control::default(), |_| {})
            .unwrap(),
        Outcome::Installed
    );
    assert_eq!(p.requests()[0].1, Some(27));
    assert_eq!(fs::read(path.final_file).unwrap(), fixture()[t.name]);
}

#[test]
fn wrong_length_and_truncated_body_do_not_publish() {
    let t = &rows()[0];
    for (mode, partial_size) in [(Reply::WrongLength, None), (Reply::Short, Some(69))] {
        let p = Proxy::new([mode, mode, mode]);
        let d = tempfile::tempdir().unwrap();
        let path = Paths::new(d.path(), t);
        assert!(
            p.client()
                .fetch(d.path(), t, Mirror::Sesse, &Control::default(), |_| {})
                .is_err()
        );
        assert_eq!(p.requests().len(), 3);
        assert!(!path.final_file.exists());
        assert_eq!(
            storage::regular(&path.partial, false).unwrap(),
            partial_size
        );
    }
}

#[test]
fn rate_limited_attempt_retries_but_not_404() {
    let t = &rows()[0];
    let p = Proxy::new([Reply::Http(429), Reply::Http(503), Reply::Http(404)]);
    let d = tempfile::tempdir().unwrap();
    let err = p
        .client()
        .fetch(d.path(), t, Mirror::Sesse, &Control::default(), |_| {})
        .unwrap_err();
    assert!(err.to_string().contains("404"));
    assert_eq!(p.requests().len(), 3);
    let p = Proxy::new([Reply::Http(404), Reply::Normal]);
    assert!(
        p.client()
            .fetch(d.path(), t, Mirror::Sesse, &Control::default(), |_| {})
            .is_err()
    );
    assert_eq!(p.requests().len(), 1);
}

#[test]
fn corrupt_existing_preserved_until_verified_repair() {
    let p = Proxy::new([
        Reply::Corrupt,
        Reply::Corrupt,
        Reply::Corrupt,
        Reply::Normal,
    ]);
    let d = tempfile::tempdir().unwrap();
    let t = &rows()[0];
    let path = Paths::new(d.path(), t);
    fs::create_dir_all(&path.directory).unwrap();
    let mut corrupted = fixture()[t.name].clone();
    corrupted[80] ^= 1;
    fs::write(&path.final_file, &corrupted).unwrap();
    let run = || {
        p.client()
            .fetch(d.path(), t, Mirror::Sesse, &Control::default(), |_| {})
    };
    assert!(run().unwrap_err().to_string().contains("SHA-256"));
    assert_eq!(fs::read(&path.final_file).unwrap(), corrupted);
    assert_eq!(run().unwrap(), Outcome::Installed);
    assert_eq!(fs::read(&path.final_file).unwrap(), fixture()[t.name]);
}

#[test]
fn pause_releases_root_lock_and_resume_reuses_bytes() {
    let d = tempfile::tempdir().unwrap();
    let p = Proxy::new([]);
    let job = Job {
        mode: Mode::Download,
        root: d.path().to_owned(),
        tables: rows(),
        mirror: Mirror::Sesse,
        awake: false,
        allow_large: false,
        allow_low_space: false,
    };
    let control = Control::default();
    let summary = jobs::run(&job, &control, &p.client(), |event| {
        if let jobs::Event::Progress(progress) = event
            && progress.name == "KQvK.rtbw"
            && progress.stage == transfer::Stage::Downloading
            && progress.done == progress.total
        {
            control.pause();
        }
    })
    .unwrap();
    assert_eq!(summary.stop, Some(Stop::Pause));
    assert_eq!((summary.installed, summary.for_later.len()), (0, 2));
    let path = Paths::new(d.path(), &rows()[0]);
    assert_eq!(fs::read(&path.partial).unwrap(), fixture()["KQvK.rtbw"]);
    assert!(!path.final_file.exists());
    storage::LibraryLock::acquire(d.path()).unwrap();
    let resumed = jobs::run(&job, &Control::default(), &p.client(), |_| {}).unwrap();
    assert!(resumed.okay());
    assert_eq!(p.requests().len(), 2); // complete but unpublished WDL had no extra transfer
}

#[test]
fn recursive_verify_labels_duplicates_corruption_and_partial() {
    let p = Proxy::new([]);
    let d = tempfile::tempdir().unwrap();
    let folder = d.path();
    let scope = rows();
    let files = fixture();
    fs::write(folder.join("KQvK.rtbz.part"), &files["KQvK.rtbz"][..20]).unwrap();
    fs::create_dir(folder.join("existing")).unwrap();
    fs::write(folder.join("KQvK.rtbw"), &files["KQvK.rtbw"]).unwrap();
    fs::write(folder.join("existing/KQvK.rtbw"), &files["KQvK.rtbw"][..20]).unwrap();
    let verified = Job {
        mode: Mode::Verify,
        root: folder.to_owned(),
        tables: scope,
        mirror: Mirror::Sesse,
        awake: false,
        allow_large: false,
        allow_low_space: false,
    };
    let mut results = Vec::new();
    let s = jobs::run(&verified, &Control::default(), &p.client(), |event| {
        if let jobs::Event::Status(name, status, _) = event {
            results.push((name, status));
        }
    })
    .unwrap();
    assert_eq!(
        (s.invalid, s.partial, s.duplicates, s.verified),
        (1, 1, 1, 0)
    );
    assert_eq!(
        results,
        [
            ("KQvK.rtbw", ResultKind::Invalid),
            ("KQvK.rtbz", ResultKind::Partial)
        ]
    );
    assert!(p.requests().is_empty() && !s.okay());
}

#[test]
fn second_writer_is_excluded_but_lock_can_be_reused() {
    let d = tempfile::tempdir().unwrap();
    let path: &Path = d.path();
    let held = storage::LibraryLock::acquire(path).unwrap();
    assert!(storage::LibraryLock::acquire(path).is_err());
    drop(held);
    assert!(storage::LibraryLock::acquire(path).is_ok());
}
