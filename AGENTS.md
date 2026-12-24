# Workspace Build & Disk-Hygiene Guidelines

This Rust workspace includes `slint` + `windows` crates, whose default dev artifacts can grow to tens of GiB if unmanaged. Keep the workspace lean by following these rules:

1. **Reuse the single workspace `target/` directory**
   - Do **not** pass ad-hoc `--target-dir` subfolders under `target/` (such as `target/publish`, `target/setup-check`, etc.).
   - Keep `[profile.dev]` lean in `Cargo.toml` (`debug = "line-tables-only"`, `incremental = false`, and `debug = 0` for `[profile.dev.package."*"]` and `[profile.dev.build-override]`). Only override with `CARGO_INCREMENTAL=1` temporarily when needed.

2. **Do not leave scratch, staging, or screenshot dumps in the workspace**
   - Put ephemeral UI audit screenshots, verification downloads, or one-off staging copies in `$env:TEMP` (or clean them up before completing a task).
   - Avoid duplicating `dist/` bundles inside `target/`.

3. **Keep `target/` under budget**
   - Run `.\scripts\clean-workspace.ps1 -Mode Status` to inspect workspace disk usage.
   - Run `.\scripts\clean-workspace.ps1` (smart Recycle-Bin cleanup, default 4 GiB budget) or `.\scripts\clean-workspace.ps1 -Mode All` after heavy build/test/release sessions.
   - When packaging locally without further release iteration, use `.\scripts\package.ps1 -CleanBuildCache`.
