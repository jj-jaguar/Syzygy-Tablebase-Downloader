# Syzygy Manager 2.0

A native desktop workbench and a companion CLI, rewritten in Rust. This release has no Python, WebView, browser, or GPU dependency.

- **Library:** Browse all 3,022 standard 3–7-piece WDL/DTZ files. Search by material or filename, pick single tables or an entire filter, and see drive free space before downloading. Large selections require an explicit confirmation.
- **Transfers:** See file and queue progress, current throughput, smoothed per-file ETA and estimated queue time. Pause, switch mirrors and resume. Cancel safely; existing data is not deleted. Failed files can be retried separately, and the session log is copyable.
- **Verify and repair:** Works offline against pinned Lichess SHA-256, full header and exact byte count. Resume even an old Python partial without publishing it until verified. A repair installs a valid replacement in a managed folder without overwriting an old file until the new bytes pass validation.
- **Portable:** Unzip the Windows x64 package. Launch **Syzygy Manager.exe**; use **syzygy.exe** for terminal and automation work. Download folders, partials and the canonical table order are shared with the Python editions. There is no automatic update installation.

Preserve Git tags and release assets for Python v1.0 and v1.1. Publish v2.0 only after v1.1 is public and the v2.0 validation artifact for the exact release commit has passed.
