use clap::{Args, Parser, Subcommand};
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};
use syzygy_manager::catalog::{self, Generation, Kind, Mirror};
use syzygy_manager::jobs::{self, Event, Job, Mode};
use syzygy_manager::transfer::{Client, Control, Stage};
use syzygy_manager::{bytes, eta, exact_bytes, platform};

#[derive(Parser)]
#[command(
    version,
    about = "Verified, resumable downloads of standard Syzygy chess endgame tablebases."
)]
struct Cli {
    #[command(subcommand)]
    command: Operation,
}

#[derive(Args, Clone)]
struct Filters {
    #[arg(long, value_enum)]
    pieces: Option<Generation>,
    #[arg(long = "type", value_enum, default_value_t = Kind::Both, ignore_case = true)]
    kind: Kind,
    #[arg(long, help = "One exact material name, for example KQvK")]
    material: Option<String>,
}

#[derive(Args, Clone)]
struct Library {
    #[arg(long, value_name = "FOLDER")]
    path: PathBuf,
    #[command(flatten)]
    filters: Filters,
}

#[derive(Args)]
struct FetchArgs {
    #[command(flatten)]
    library: Library,
    #[arg(long, value_enum, default_value = "lichess")]
    mirror: Mirror,
    #[arg(long, help = "Consent to a selection with 1 TiB or more of table data")]
    yes: bool,
    #[arg(long)]
    allow_low_space: bool,
    #[arg(long)]
    keep_awake: bool,
}

#[derive(Subcommand)]
enum Operation {
    #[command(about = "Show the pinned standard catalog without internet access")]
    Catalog {
        #[command(flatten)]
        filters: Filters,
        #[arg(long)]
        list: bool,
    },
    #[command(about = "Report estimated additional bytes and exact drive free space")]
    Space(Library),
    #[command(about = "Download or resume; skip only verified bytes")]
    Download(FetchArgs),
    #[command(about = "Verify any recursive library layout without internet access")]
    Verify(Library),
    #[command(about = "Replace bad managed files and install any missing selected files")]
    Repair(FetchArgs),
    #[command(about = "Check GitHub for a newer stable release; never installs anything")]
    UpdateCheck,
}

fn select_rows(filters: Filters, default: Generation) -> Result<Vec<catalog::Table>, String> {
    let tables = catalog::bundled().map_err(ToString::to_string)?;
    let rows = catalog::selected(
        tables,
        filters.pieces.unwrap_or(default),
        filters.kind,
        filters.material.as_deref(),
    );
    if rows.is_empty() {
        return Err(
            "No matching tables in this selection. Try --material KQvK and check the piece count."
                .into(),
        );
    }
    Ok(rows)
}

fn selection(mode: Mode, args: FetchArgs) -> Result<Job, String> {
    Ok(Job {
        mode,
        root: args.library.path,
        tables: select_rows(args.library.filters, Generation::Small)?,
        mirror: args.mirror,
        awake: args.keep_awake,
        allow_large: args.yes,
        allow_low_space: args.allow_low_space,
    })
}

fn execute(op: Operation) -> Result<u8, String> {
    let job = match op {
        Operation::Catalog { filters, list } => {
            let rows = select_rows(filters, Generation::All)?;
            println!(
                "{} files | {} bytes",
                rows.len(),
                rows.iter().map(|t| t.size).sum::<u64>()
            );
            if list {
                for t in rows {
                    println!("{}\t{}\t{}", t.name, t.size, t.checksum());
                }
            }
            return Ok(0);
        }
        Operation::Space(library) => {
            let rows = select_rows(library.filters, Generation::Small)?;
            let info = syzygy_manager::storage::inspect(&library.path, &rows)
                .map_err(|e| e.to_string())?;
            println!(
                "Additional: {} estimated | Drive free: {}.",
                exact_bytes(info.needed),
                exact_bytes(info.free)
            );
            println!(
                "Existing same-size files must still pass SHA-256; repairs may need extra space."
            );
            return Ok(u8::from(info.needed > info.free));
        }
        Operation::Verify(library) => Job {
            mode: Mode::Verify,
            root: library.path,
            tables: select_rows(library.filters, Generation::Small)?,
            mirror: Mirror::Lichess,
            awake: false,
            allow_large: false,
            allow_low_space: false,
        },
        Operation::Download(args) => selection(Mode::Download, args)?,
        Operation::Repair(args) => selection(Mode::Repair, args)?,
        Operation::UpdateCheck => {
            match platform::latest_release()? {
                Some(tag) => println!("New stable release: {tag}\n{}", syzygy_manager::RELEASES),
                None => println!("No newer stable release found."),
            }
            return Ok(0);
        }
    };
    let control = Control::default();
    let signal = control.clone();
    ctrlc::set_handler(move || signal.cancel()).map_err(|e| e.to_string())?;
    let terminal = io::stderr().is_terminal() && std::env::var("TERM").as_deref() != Ok("dumb");
    let mut last = Instant::now() - Duration::from_secs(2);
    let mut showing = false;
    let summary = jobs::run(&job, &control, &Client::default(), |event| match event {
        Event::Progress(p) if terminal && last.elapsed() > Duration::from_millis(330) => {
            last = Instant::now();
            let phase = match p.stage {
                Stage::Checking => "SHA-256",
                Stage::Downloading => "Downloading",
                Stage::Retrying => "Retrying",
            };
            let rate = p
                .speed
                .map_or_else(String::new, |s| format!(" @ {}/s", bytes(s as u64)));
            eprint!(
                "\r\x1b[2K[{}/{}] {} · {} {:.1}%{} · file {} · queue {}",
                p.current,
                p.files,
                p.name,
                phase,
                100. * p.done as f64 / p.total as f64,
                rate,
                p.file_eta.map_or("—".into(), eta),
                p.queue_eta.map_or("—".into(), eta)
            );
            let _ = io::stderr().flush();
            showing = true;
        }
        Event::Progress(_) => {}
        Event::Log(_) | Event::Status(..) => {
            if showing {
                eprint!("\r\x1b[2K");
                let _ = io::stderr().flush();
                showing = false;
            }
            if let Event::Log(message) = event {
                println!("{message}");
            } else if let Event::Status(name, result, detail) = event {
                println!("{}: {name} · {detail}", result.label());
            }
        }
    })
    .map_err(|e| match e {
        jobs::Error::Large(s) => {
            format!("{s} Review 'syzygy catalog' or 'syzygy space', then use --yes.")
        }
        jobs::Error::Space { .. } => {
            format!("{e} Free space, select fewer files, or use --allow-low-space.")
        }
        _ => e.to_string(),
    })?;
    if showing {
        eprintln!();
    }
    println!(
        "{}",
        if job.mode == Mode::Verify {
            summary.verify_text()
        } else {
            summary.download_text()
        }
    );
    if summary.stop.is_some() {
        println!("Cancelled. Unfinished downloads remain in .part files.");
        Ok(130)
    } else if summary.okay() {
        println!("All selected files verified.");
        Ok(0)
    } else {
        println!("The selection is incomplete or failed verification.");
        Ok(1)
    }
}

fn main() -> ExitCode {
    match execute(Cli::parse().command) {
        Ok(code) => code.into(),
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    }
}
