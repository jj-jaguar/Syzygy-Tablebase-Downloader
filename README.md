# Syzygy Manager v1.1 · final Python edition

Download, resume and verify standard **3–7-piece Syzygy chess endgame tablebases**. Pick WDL (win/draw/loss), DTZ (distance to zeroing), or both. Keep your library if you change mirrors or upgrade from v1.0. No Python dependencies and no account.

![Original terminal interface](Screenshot%201.png)

## Start here

**Windows:** use the versioned executable attached to the [v1.1 release, when published](../../releases/tag/v1.1). The old `syzygy_manager.exe` still in the source tree is **v1.0**, not a v1.1 build. The [original v1.0 release](../../releases/tag/v1.0) is preserved.

**From source (Python 3.10+):** download the whole source archive or clone the repository. The program needs `syzygy_core.py` and `data/standard.tsv` beside the entry point; copying only the main script will not work.

```sh
git clone https://github.com/jj-jaguar/Syzygy-Tablebase-Downloader.git
cd Syzygy-Tablebase-Downloader
python syzygy_manager.py
```

Choose operation → generation → mirror (download only) → storage folder → type → optional exact endgame. Leave the endgame blank to select the whole group. For downloads, choose whether to prevent sleep. Use **B** for the previous screen, **D** for support, **Q** to quit. Ctrl+C interrupts an active download without publishing incomplete data.

### Try it with just 5,664 bytes

```sh
python syzygy_manager.py download --path ./my-tables --pieces 345 --material KQvK
python syzygy_manager.py verify   --path ./my-tables --pieces 345 --material KQvK
```

Replace `python syzygy_manager.py` with the executable name if using the Windows binary. `catalog --list` lists filenames, exact bytes and published SHA-256 values without a network request. Use `--help` or `download --help` for all options. Scripts return **0** for complete success, **1** for an incomplete/failed operation, **2** for invalid command usage, and **130** for Ctrl+C.

## What's in your library

| Generation | WDL | DTZ | Output folders |
| --- | ---: | ---: | --- |
| 3, 4 and 5 pieces | 145 | 145 | Syzygy345WDL, Syzygy345DTZ |
| 6 pieces | 365 | 365 | Syzygy6WDL, Syzygy6DTZ |
| 7 pieces | 1,001 | 1,001 | Syzygy7WDL, Syzygy7DTZ |

All 3,022 files together total 18,550,113,699,360 bytes (about 16.87 TiB). Selection and transfer order are identical across mirrors. Download sizes come from the [published canonical inventory](https://tablebase.lichess.ovh/tables/standard/bytes.tsv), not estimates based on a file count. The disk warning gives an *estimate of additional space* after reusable files; repairing a bad existing file can temporarily need space for a replacement.

* **Resume:** New transfers use `.part`; existing v1.0 short files with the right header are migrated when resumed. The manager validates byte ranges and file lengths and supports mirrors that return a full file instead of the requested range. Switch between Lichess (HTTPS) and Sesse (HTTP) at the next run. Sesse is not encrypted in transit; neither mirror can install data that does not match the bundled digest. A persistent `.syzygy-manager.lock` coordinates writers; its mere presence does not indicate an active download.
* **Integrity:** SHA-256, full four-byte header and exact byte count must match before a file is skipped or installed. Completed downloads replace the engine-visible filename atomically. Partial, missing, unreadable, invalid and duplicate files are reported separately. Verification checks existing libraries recursively, offline, without rewriting anything. Checking a large library reads it from disk and can take time.
* **Catalog:** The bundled [Lichess standard SHA-256 list](https://tablebase.lichess.ovh/tables/standard/sha256), [paths](https://tablebase.lichess.ovh/tables/standard/download.txt) and sizes are pinned together. An unavailable or partly served directory listing cannot produce a false “all complete.” A file unavailable on the chosen mirror is a failure, not a skipped table. This release intentionally covers standard chess only, not Gaviota, variants or DTZ-no-rounding alternatives.
* **Feedback:** Smoothed per-file download speed and ETA on interactive terminals, bounded retries, a disk-space warning, and separate verified-existing, downloaded, failed and unattempted counts. After three consecutive file failures the queue stops instead of making thousands of failing requests.
* **Keep awake:** Optional on Windows (native power API), macOS (`caffeinate`), and Android/Termux with working `termux-wake-lock` and `termux-wake-unlock`. Released on normal completion, errors or Ctrl+C. Unsupported platforms are reported, not labeled active.
* **Update notification:** The interactive menu checks for a newer published stable GitHub release in the background. Nothing is auto-installed. Disable with `python syzygy_manager.py --no-update`. Noninteractive commands make no update check.

## Validation and packaging

```sh
python -m unittest -v
python tools/smoke_cli.py
# Opt-in public-network smoke: tiny examples for every generation/type, both mirrors
python tools/smoke_live.py
```

The offline integration smoke operates the normal menu, downloads from a loopback fixture, resumes, repairs deliberate local corruption and checks exit statuses. The same test can take `--exe PATH` to validate a frozen binary from outside its source directory. The [validation-only workflow](.github/workflows/python-validation.yml) exercises Linux, macOS and Windows source, then builds and exercises the actual Windows x64 executable against both a loopback fixture and the live mirrors (KQvK only). It hashes that same executable. It uploads a **candidate** artifact, never a GitHub Release. Publish that tested artifact only after the matching commit's checks pass.

For catalog maintainers: `python tools/refresh_catalog.py` reproduces the TSV from the three upstream manifests. Review any change in upstream counts/path rules, original manifest fingerprints and the pinned catalog fingerprint in `syzygy_core.py`. The two tiny [test fixture files](tests/kqvk-fixture.json) are the KQvK WDL/DTZ pair from the same Lichess mirror, stored as base64 for portable offline tests.

## Credits and support

Syzygy format: Ronald de Man. Table hosting: Lichess and Sesse. Thanks to **[piano-miles (Miles Waugh), PR #1](../../pull/1)** for the original smoothed ETA contribution and fixes to timeout, interrupted-operation and oversized-file handling. v1.1 carries that idea forward with a monotonic clock and a verified byte total.

Developer: **JJ_JAGUAR**. Press **D** in the menu for the original support addresses. [MIT license](LICENSE).
