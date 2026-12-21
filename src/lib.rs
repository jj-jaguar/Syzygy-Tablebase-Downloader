pub mod catalog;
pub mod catalog_view;
pub mod jobs;
pub mod platform;
pub mod storage;
pub mod transfer;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const PROJECT: &str = "https://github.com/jj-jaguar/Syzygy-Tablebase-Downloader";
pub const RELEASES: &str = "https://github.com/jj-jaguar/Syzygy-Tablebase-Downloader/releases";
pub const LARGE_DOWNLOAD: u64 = 1 << 40;

pub fn bytes(value: u64) -> String {
    let labels = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut unit = 0;
    let mut n = value as f64;
    while n >= 1024.0 && unit < labels.len() - 1 {
        unit += 1;
        n /= 1024.0;
    }
    if unit == 0 {
        format!("{value} B")
    } else {
        format!("{n:.2} {}", labels[unit])
    }
}

pub fn exact_bytes(value: u64) -> String {
    let s = value.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i != 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    format!("{} · {out} bytes", bytes(value))
}

pub fn eta(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "—".into();
    }
    let seconds = seconds.ceil() as u64;
    if seconds >= 86_400 {
        format!(
            "{}d {:02}h {:02}m",
            seconds / 86_400,
            seconds / 3600 % 24,
            seconds / 60 % 60
        )
    } else {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    }
}
