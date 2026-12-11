# Phase-0 validation baseline

Use this reference to reproduce the defects before changing production code.
It records Linux validation and synthetic regression tests, not live-site
compatibility or security certification.

## Environment

The baseline was captured on 2026-12-10 with:

- Repository commit: `e1a133f173857cb715d67fe4b33d5b044824ca73`.
- Package: `scrapmf 1.5.17`.
- Platform: Linux.
- Compiler: `rustc 1.100.0 (0ef1bc386 2026-11-09)`.
- Cargo: `cargo 1.100.0 (3acc79c0c 2026-11-05)`.

## Run the standard checks

From the repository root, run:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --all-features --locked --no-fail-fast
cargo build --release --locked
```

Before adding the reproductions, all four commands passed: 422 unit tests,
23 integration tests and no doc tests. The integration count includes one
trycmd harness that executes five command scenarios.

The phase-0 reproductions do not change production code. They are explicitly
ignored in the standard suite until their associated fixes land. An ordinary
test run must report these six ignored tests separately from passing tests.

## Reproduce the known failures

On Linux, install Python 3 before running the process-level reproductions.
From the repository root, run:

```sh
cargo test --all-features --locked --test known_regressions -- --ignored
```

At this baseline, all six tests fail at their intended contract assertions.
The following table maps the observed failures to the audit identifiers:

| ID | Test | Observed behavior |
|---|---|---|
| E03 | `non_tty_sigint_preserves_completed_archive_entries` | SIGINT loses an archive key committed by the backend before cancellation. |
| E04 | `json_dry_run_stdout_is_one_json_document` | A media URL precedes the JSON document on stdout. |
| E06 | `missing_named_cookie_profile_never_selects_another_identity` | A missing named profile does not prevent backend execution; the resolver falls back to session defaults. |
| E07 | `failed_archive_merge_keeps_a_recoverable_working_store` | A failed canonical merge removes the working store containing completed keys. The CLI still exits successfully. |
| E08 | `external_site_edit_invalidates_configuration_cache` | A second config load returns the old filename template after an external site-file edit. |
| E13 | `tiktok_filter_preserves_the_option_after_a_valueless_flag` | Filtering `--get-urls` also drops the following `--videos-only` option. |

These tests assert desired behavior, not the defective baseline behavior.
Exit status 101 from the reproduction command is expected while the defects
remain. Do not use `--include-ignored` as a release gate until the failures
are fixed.

To run one reproduction, use its test name:

```sh
cargo test --locked --test known_regressions \
  json_dry_run_stdout_is_one_json_document -- --ignored --exact
```

When fixing a defect, remove that test's `#[ignore]`, then run the reproduction
and the standard checks. If the recovery-store format changes, update the E07
test to inspect that format without weakening the completed-key assertion.

## Test isolation and limitations

The six reproductions use temporary XDG directories, synthetic account names
and fake backends. They do not download media or read real cookie values.
The cache test runs in a subprocess to exercise the production cache without
mutating the shared test process's environment. The signal test uses a bounded
supervisor that cleans up surviving process groups.

The rest of the existing suite is not fully hermetic. For example,
`no_init_side_effects::doctor_initializes_config` isolates the config directory
but can discover installed backends through the host data directory and PATH.
Some browser/keyring tests also inspect host availability. Passing that suite
does not establish a clean-machine installation contract.

Windows, Termux, Rust 1.88, live authentication, backend downloads and the
TikTok ledger format require separate validation. They were not tested by
this phase-0 run. The other audit findings remain code-review findings, not
failures reproduced by these six tests.
