# Syzygy Manager 2.0

A native desktop workbench and CLI for **standard 3–7-piece Syzygy chess endgame tablebases**. Download, safely resume, and verify WDL (win/draw/loss) and DTZ (distance to zeroing). The Rust rewrite has no Python, WebView, browser, or GPU requirement.

## Start here

**Windows 10/11 x64:** From [Releases](../../releases), extract the portable v2.0 ZIP into a local folder. Double-click **Syzygy Manager.exe**. The optional **syzygy.exe** beside it is the CLI. No installer or admin rights are required. If the v2.0 asset isn't listed, use the [last Python release](../../releases/tag/v1.1) or build the candidate from source below. [Python v1.0](../../releases/tag/v1.0) is also preserved.

1. Choose a **Library folder**. You can reuse your existing Python-era folder as-is.
2. Select **3–5**, **6**, **7**, or **All**; choose **WDL**, **DTZ**, or both. Search for an ending (try `KQvK.rtb`), tick files individually, or **Select results** to select all matches across pages. Use **Show selected only** to review them before starting.
3. Choose **Lichess HTTPS** or **Sesse HTTP**. Then choose **Download / Resume**, **Verify offline**, or **Repair**. The download screen shows exact free bytes and an estimate of additional space. A selection of **1 TiB or more** always requires explicitly typing **DOWNLOAD**; low space requires a second, independent acknowledgment.
4. Use **Transfers** to see the file, total queue, speed, file ETA, estimated queue ETA, and log. Pausing closes the transfer and releases the folder lock, so you can switch mirrors. Cancel or close safely without deleting partials. **Retry remaining** touches unfinished/failed transfers, not successful files. Downloads also check for three consecutive failures before continuing through a very large queue.

**Settings & support** has window scaling, optional keep-awake during downloads, notification-only stable release checks, and author/host credits. Settings are session-local; start the app with `--library PATH` to prefill a known folder or `--no-update` to disable the optional update lookup. Downloads and verification never run automatically on launch.

## Use the CLI or build from source

Use Rust/Cargo **1.88+**, including a C compiler for the networking dependency. Windows source builds use Rust MSVC and the Visual Studio C++ Build Tools. The default CLI build does not depend on a display server. For the optional Linux desktop, use a supported Wayland or X11 desktop with normal font and xkbcommon libraries; enter a path directly, or install Zenity/KDialog for folder browsing.

```sh
cargo build --locked --release --bin syzygy
cargo build --locked --release --features desktop --bin syzygy-gui
```

The packaged Windows filenames are `syzygy.exe` and `Syzygy Manager.exe`. For macOS, Linux, and headless systems, use the CLI from `target/release/syzygy` or copy it to your PATH. In Termux, install its Rust toolchain and a C toolchain first, put the library on a volume with enough space, and grant filesystem access if needed. The Termux CLI uses `termux-wake-lock` and `termux-wake-unlock` when available. It does not open a graphical activity.

Download and verify the two KQvK files with a total of just **5,664 bytes**:

```sh
syzygy catalog --list --material KQvK
syzygy space --path ./my-tables --material KQvK
syzygy download --path ./my-tables --material KQvK
syzygy verify --path ./my-tables --material KQvK
syzygy repair --path ./my-tables --material KQvK --mirror sesse
```

Options: `--pieces 345|6|7|all`, `--type wdl|dtz|both`, `--material KQvK`, `--mirror lichess|sesse`, `--keep-awake`, `--yes` for selections of at least 1 TiB, and separately `--allow-low-space` to override a disk warning. See each command's `--help`. `update-check` is an explicit GitHub check, not an installer. Exit codes: **0** complete, **1** incomplete or failed, **2** invalid command syntax, **130** interrupted with Ctrl+C. A blocked socket read may need up to about ten seconds to return before a safe pause or cancellation finishes.

## The library is compatible with Python v1.0 / v1.1

| Generation | WDL | DTZ | Existing managed directories |
|---|---:|---:|---|
| 3, 4 and 5 pieces | 145 | 145 | `Syzygy345WDL`, `Syzygy345DTZ` |
| 6 pieces | 365 | 365 | `Syzygy6WDL`, `Syzygy6DTZ` |
| 7 pieces | 1,001 | 1,001 | `Syzygy7WDL`, `Syzygy7DTZ` |

- The **3,022** files total **18,550,113,699,360 bytes** (about **16.87 TiB**). The app carries an immutable, checksum-checked snapshot of Lichess's [standard sizes](https://tablebase.lichess.ovh/tables/standard/bytes.tsv), [checksums](https://tablebase.lichess.ovh/tables/standard/sha256) and [paths](https://tablebase.lichess.ovh/tables/standard/download.txt). Both mirrors use the same filename ordering and verified bytes. A file absent from the chosen mirror is a failure, not a skipped table.
- New transfers write to `.part`. Short v1.0 files with an intact prefix move into that working name; existing v1.1 `.part` files are reused directly. Invalid ranges, wrong headers, short/oversized bodies, and SHA-256 mismatches never install a new engine-visible file. Completed files are atomically renamed after size, format and digest validation. Sesse is HTTP, but its files still have to match the bundled digest.
- **Verify** recursively checks files in an arbitrary existing library, offline. It reports partial, missing, invalid, unreadable and duplicate copies. **Repair** operates only on the usual managed directories (and installs missing selected files there); it never deletes or changes duplicate copies elsewhere. Re-run Verify and move or remove bad duplicates manually. Verification and skipping an existing file both read it from disk for SHA-256.
- Free drive space is measured in exact bytes. Additional download space is an estimate based on current file lengths, including resumable bytes; equal-size files must still pass SHA-256. A corrupted existing file may need extra temporary space. Reported queue ETA excludes hashing, reconnect and retry overhead. An inert `.syzygy-manager.lock` file can be left behind without an active writer.
- The catalog is for standard Syzygy only. It does not mix in Gaviota, variants, or DTZ-no-rounding data.

## Tests and releases

```sh
cargo test --locked --all-features
cargo clippy --locked --all-targets --all-features -- -D warnings
python tools/smoke_desktop.py --exe target/release/syzygy-gui --evidence ./desktop-evidence
python tools/smoke_rust_live.py --exe target/release/syzygy
```

Python in these commands is only a test harness and is not included in the application. The native desktop smoke creates a real window and drives its worker over a loopback mirror using two tiny fixtures. It requires a real second HTTP range after pause and resume. The opt-in live mirror smoke uses only one small pair per generation; it does not fetch a whole generation.

The [validation-only workflow](.github/workflows/rust-validation.yml) runs source tests on Linux/macOS/Windows, runs the actual Linux desktop under Xvfb, and runs the **staged Windows x64 GUI and CLI** before hashing and uploading a portable test artifact. It never publishes Git tags or releases. Release only the tested bytes for the resolved commit, after Python v1.1. See [release notes](docs/RELEASE-NOTES.md).

## Credits

JJ_JAGUAR • Syzygy format by Ronald de Man • Hosting by Lichess and Sesse • Smoothed ETA based on [piano-miles’s PR #1](../../pull/1). Original support addresses are shown in the desktop app. [MIT license](LICENSE).
