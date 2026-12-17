# Handoff: ScrapMF phase 4 (incomplete)

## State and constraints

This handoff records phase 4 work on `develop`. Do not reset, discard, or
overwrite the current worktree. Do not commit unless the user asks.

Phase 4 is **not complete**. Core installer/plugin lifecycle, archive identity,
provider-contract, and Firefox WAL-snapshot fixes are implemented. Cross-platform
and live-profile validation remain, along with the process review listed below.
Phase 5 has not started.

## Progress update — 2026-12-16

Implemented in the current worktree:

- Setup now propagates Python/pip failures, uses the interpreter selected during
  detection, verifies the exact gallery-dl pin, and fails when a managed install
  does not produce both pinned executables. Isolated `setup --yes` integration
  tests use fake Python programs to cover failed installs and false-success
  installers. Its setup subprocesses use bounded process handling.
- Threads/TikTok are not reported enabled without a venv entry point and a
  version marker. TikTok installation now verifies its entry point before
  writing the marker. CLI-level tests cover incomplete and valid prior installs.
- Checked the pinned PyPI source distributions for `threadstractormf 1.4.0` and
  `tikstractormf 1.6.0` (stored outside the repository under
  `/tmp/opencode/scrapmf-pinned-contracts/`). TikTok stories use
  `--stories-only`; the planner and provider now agree, and generated CLI
  options have a regression test. Its ledger is `(post_id, index)` with an
  optional `version` used for mutable media; the bridge explicitly ignores
  that revision field in ScrapMF's canonical item identity.
- Instagram archive identity recognizes `/stories/<account>/`, rejects
  accountless media URLs such as `/p/<code>/`, and has regression coverage.
- Firefox cookie capture now snapshots the database through SQLite's online
  backup API, which includes committed WAL pages; a WAL-mode regression test
  verifies this. The dependency uses bundled SQLite, already used by this
  project.
- `run_inherited_checked` no longer applies an installation deadline to live
  scrapes. Setup commands use explicit installation limits.

## Remaining validation

- No Windows, Termux, or Rust 1.88 target is installed here. Validate the
  bundled SQLite backup API and process-tree behavior on those platforms.
- Exercise Firefox against real browser versions/profile schemas; the current
  tests use a synthetic Firefox-compatible schema.
- Process-tree termination on Windows, pipe-inheritor edge cases, and live
  provider output-volume limits still need platform/integration review.
- Remaining direct process invocations found by the source audit are the
  Windows console `chcp` helper, editor launches, and the signal-handler
  subprocess test; they are not scrape/setup provider invocations.

## Remaining work

1. Review the TikTok ledger's optional `version` behavior for mutable profile
   pictures. The current canonical archive intentionally ignores that revision;
   preserve or change that policy only with explicit compatibility tests.
2. Test Firefox snapshots against real Firefox profiles and schema variants.
   The online backup API is verified with a synthetic WAL-mode database; no
   Firefox profile was available on this machine.
3. Review Windows process-tree termination, stalled descendants, line handling,
   and actual provider output limits. These require platform/integration
   validation unavailable in this Linux-only environment.
4. Keep phase 5 separate: `install.sh`, Arch packages, CI/MSRV, platform checks,
   and broader documentation review.

## Checks run in this session

- `cargo fmt --all -- --check` passed.
- `cargo check --locked --all-targets` passed.
- `cargo clippy --all-targets --all-features --locked -- -D warnings` passed.
- `cargo test --all-features --locked --no-fail-fast` passed (468 unit tests and
  all integration tests).
- `cargo build --release --locked` passed.
- Windows, Termux, Rust 1.88, and live Firefox profiles remain unvalidated.

Re-run the checks above after any further implementation, and update this
handoff with remaining findings.
