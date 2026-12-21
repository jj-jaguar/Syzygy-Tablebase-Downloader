//! Scoped sleep inhibition and notification-only version checks.
use crate::VERSION;
use std::io::{self, Read};
#[cfg(target_os = "macos")]
use std::process::Child;
#[cfg(not(windows))]
use std::process::Command;
use std::time::Duration;

#[derive(Debug)]
pub struct Awake {
    pub status: String,
    #[allow(dead_code)]
    guard: Guard,
}

#[derive(Debug)]
enum Guard {
    None,
    #[cfg(windows)]
    Windows(std::marker::PhantomData<std::rc::Rc<()>>),
    #[cfg(target_os = "macos")]
    Mac(Child),
    #[cfg(all(unix, not(target_os = "macos")))]
    Termux(std::path::PathBuf),
}

impl Awake {
    pub fn acquire(asked: bool) -> Self {
        if !asked {
            return Self {
                status: "Disabled".into(),
                guard: Guard::None,
            };
        }
        match Self::system() {
            Ok(guard) => Self {
                status: "Active while downloading".into(),
                guard,
            },
            Err(e) => Self {
                status: format!("Unavailable: {e}"),
                guard: Guard::None,
            },
        }
    }

    #[cfg(windows)]
    fn system() -> io::Result<Guard> {
        use windows_sys::Win32::System::Power::{
            ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
        };
        let result = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Guard::Windows(std::marker::PhantomData))
    }

    #[cfg(target_os = "macos")]
    fn system() -> io::Result<Guard> {
        let mut child = Command::new("/usr/bin/caffeinate")
            .args(["-i", "-w", &std::process::id().to_string()])
            .spawn()?;
        if child.try_wait()?.is_some() {
            return Err(io::Error::other("caffeinate did not start"));
        }
        Ok(Guard::Mac(child))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    fn system() -> io::Result<Guard> {
        let Some(prefix) = std::env::var_os("PREFIX") else {
            return Err(io::Error::other(
                "Keep awake is supported on Windows, macOS and Termux",
            ));
        };
        let bin = std::path::PathBuf::from(prefix).join("bin");
        let unlock = bin.join("termux-wake-unlock");
        if unlock.is_file()
            && Command::new(bin.join("termux-wake-lock"))
                .status()?
                .success()
        {
            return Ok(Guard::Termux(unlock));
        }
        Err(io::Error::other("Termux wake-lock helpers did not start"))
    }

    #[cfg(not(any(windows, unix)))]
    fn system() -> io::Result<Guard> {
        Err(io::Error::other("Not supported here"))
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        match &mut self.guard {
            Guard::None => {}
            #[cfg(windows)]
            Guard::Windows(_) => {
                use windows_sys::Win32::System::Power::{ES_CONTINUOUS, SetThreadExecutionState};
                if unsafe { SetThreadExecutionState(ES_CONTINUOUS) } == 0 {
                    eprintln!("Could not restore the system sleep policy.");
                }
            }
            #[cfg(target_os = "macos")]
            Guard::Mac(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            Guard::Termux(command) => {
                if !Command::new(command).status().is_ok_and(|s| s.success()) {
                    eprintln!("Could not release the Termux wake lock.");
                }
            }
        }
    }
}

fn version(raw: &str) -> Option<[u32; 3]> {
    let raw = raw.strip_prefix(['v', 'V']).unwrap_or(raw);
    let mut result = [0; 3];
    for (i, section) in raw.split('.').enumerate() {
        if i >= 3 || section.is_empty() || !section.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        result[i] = section.parse().ok()?;
    }
    Some(result)
}

pub fn latest_release() -> Result<Option<String>, String> {
    let resp = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(6))
        .redirects(0)
        .build()
        .get("https://api.github.com/repos/jj-jaguar/Syzygy-Tablebase-Downloader/releases/latest")
        .set("Accept", "application/vnd.github+json")
        .set("User-Agent", &format!("SyzygyManager/{VERSION}"))
        .call()
        .map_err(|e| format!("Could not check for a new stable release: {e}"))?;
    let mut body = Vec::new();
    resp.into_reader()
        .take(65537)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    if body.len() > 65536 {
        return Err("Release notification exceeded its size limit.".into());
    }
    parse_release(&body)
}

fn parse_release(body: &[u8]) -> Result<Option<String>, String> {
    let info: serde_json::Value = serde_json::from_slice(body).map_err(|e| e.to_string())?;
    if info["draft"].as_bool() != Some(false) || info["prerelease"].as_bool() != Some(false) {
        return Ok(None);
    }
    let tag = info["tag_name"].as_str().ok_or("Missing release tag.")?;
    Ok(match (version(tag), version(VERSION)) {
        (Some(latest), Some(this)) if latest > this => Some(tag.into()),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_update_only() {
        for (tag, pre, result) in [
            ("v1.1", false, None),
            ("v2.0", false, None),
            ("v2.0.0-beta", false, None),
            ("v2.1", true, None),
            ("3", false, Some("3")),
        ] {
            let json = format!(r#"{{"tag_name":"{tag}","prerelease":{pre},"draft":false}}"#);
            assert_eq!(parse_release(json.as_bytes()).unwrap().as_deref(), result);
        }
    }

    #[test]
    fn sleep_not_requested_is_disabled() {
        assert_eq!(Awake::acquire(false).status, "Disabled");
    }
}
