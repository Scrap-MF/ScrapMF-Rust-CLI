# Handoff: ScrapMF phase 4 (incomplete)

## State and constraints

This handoff is for the next AI working in this repository. The worktree contains
the user's original uncommitted changes and completed phases 1–3, plus partial
phase 4 work. Do not reset, checkout, or overwrite those changes. Do not commit.
The user's instruction was to finish quickly and leave unfinished work in this
document.

Phase 4 is **not complete**. The process-execution foundation below is partially
implemented. Installer/plugin lifecycle, archive identity/ledger, and validation
remain. Phase 5 has not started.

## Partial phase 4 changes made

- Added `src/process/bounded.rs` and `ProcessLimits` in `src/process/mod.rs`:
  bounded reader queues, output byte limits, line length limits, timeouts,
  process-group termination, cancellation checks, and pipe-inheritor protection.
- Routed `Executor::run_streaming`, `run_inherited_checked`, and captured
  commands through the shared process implementation. Captured commands now
  use a 30-second/16-MiB default; plugin/install-style inherited commands use a
  15-minute limit; probes can use 5 seconds/256 KiB.
- Added process errors in `src/error.rs` and tests in `src/process/executor.rs`.
- Routed curl, keyring, Chromium cookie helpers, and MediaScan invocations
  through `Executor`.
- Activated a native read-only Firefox SQLite cookie reader in
  `src/config/cookies/firefox.rs`, with a synthetic DB test. The caller's
  snapshot creation and the old external TSV helper still need review.
- Added a verified PyPI source snapshot under
  `/tmp/opencode/scrapmf-phase4-1kwf8yru/provider-sources/` for pinned
  `threadstractormf 1.4.0` and `tikstractormf 1.6.0`. This temporary evidence is
  not part of the repository and may not persist.

## Known unfinished / failing findings

1. `setup` still has the identified installation defects:
   - `install_via_python` returns `()` and may report an unusable install as
     success.
   - Installer detection can select `python` but hardcodes `python3`.
   - `verify_system_install` only prints a note when the binary is absent.
   - The pip failure path prints fallback guidance, then `run` can still succeed.
   Reproduce by adding a fake Python to an isolated `PATH` that exits successfully
   without installing gallery-dl; `scrapmf setup --yes` must fail unless a
   usable backend is verified. Also test pip failure and selected interpreter.

2. Plugin state still treats a venv directory as enabled. An incomplete venv
   without the entrypoint/version marker reports `Enabled("unknown ...")`.
   Reproduce with `scrapmf plugins list` after creating only
   `$XDG_DATA_HOME/scrapmf/plugins/{threads,tiktok}/venv/`. Fix state detection
   and installation markers for both plugins, retaining compatibility with
   valid prior installations.

3. Validate pinned provider CLI contracts against the source snapshot:
   TikTok's published CLI uses `--stories-only`; inspect and correct any
   mismatch in `src/providers/`. Check every emitted option, not only stories.
   Confirm the TikTok archive/ledger contract before bridging it to ScrapMF;
   do not assume it is identical to Threads.

4. Fix archive account extraction for Instagram paths such as `/stories/name/`
   and `/p/CODE/`; establish a safe accountless URL policy without grouping
   unrelated URLs into pseudo-accounts. Inspect `src/application/archive.rs`
   and `src/sites/registry.rs`; preserve existing JSONL/recovery data.

5. The Firefox native reader is only partially consolidated. Verify safe
   snapshotting of a live Firefox DB (including WAL), URI/domain matching,
   actual schema compatibility, and whether a native bundled SQLite dependency
   is acceptable on all supported targets. Remove the dead external reader only
   after confirming no other caller depends on it.

6. Process implementation needs a thorough correctness pass before relying on
   it: simultaneous stdout/stderr draining, signal behavior, Windows descendant
   termination, inherited-checked output compatibility, stalled descendants,
   line callbacks/blank lines, and intentional limits for real provider output.
   In particular, `run_inherited_checked` currently routes through the
   installation timeout and prints captured output line-by-line; ensure callers
   that are long-running downloads keep no overall timeout and do not regress
   UX. Check every direct `Command::output/status` call in the repository.

## Checks run in this session

- `cargo fmt --all` completed.
- `cargo check --locked --all-targets` completed (before the final removal of the
  unused import; rerun to confirm warning-free).
- `cargo test --locked --test setup_safety` exposed three failures described
  above. The temporary failing test file was removed so it does not poison the
  suite; reproduce these cases with new focused tests when fixing the defects.
- `cargo test --locked --lib process::executor::tests` passed after the bounded
  executor was introduced, before later call-site changes. Rerun it.
- No full suite, Clippy, release build, Windows, or Termux validation was done
  for this phase.

## Suggested next steps

1. Review the current diff and run `cargo fmt --all -- --check`,
   `cargo check --locked --all-targets`, and the focused process tests.
2. Complete setup error propagation and Python selection, then add isolated
   regression tests (HOME/XDG/PATH).
3. Fix plugin availability checks and test incomplete and complete installations.
4. Fix provider argument contracts and archive identity only after confirming
   exact pinned-provider behavior.
5. Finish Firefox consolidation, then run full validation:
   `cargo clippy --all-targets --all-features --locked -- -D warnings`,
   `cargo test --all-features --locked`, and
   `cargo build --release --locked`.
6. Keep phase 5 separate; it covers `install.sh`, Arch packages, CI/MSRV,
   platform checks, and broader documentation review.
