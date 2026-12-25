# scrapmf — Safe, interactive archiver for social media galleries

> A friendly front-end for archiving your own galleries. `scrapmf` does not
> reimplement downloading — it securely drives a bundled, version-pinned
> [gallery-dl](https://codeberg.org/mikf/gallery-dl).

[![Rust](https://img.shields.io/badge/rust-1.88%2B-orange)](https://www.rust-lang.org)
[![License](https://img.shields.io/badge/license-GPL--3.0-blue)](LICENSE)
[![CI](https://github.com/Scrap-MF/ScrapMF-Rust-CLI/actions/workflows/ci.yml/badge.svg)](https://github.com/Scrap-MF/ScrapMF-Rust-CLI/actions/workflows/ci.yml)

---

## What is scrapmf?

A single-binary CLI that archives content from social and media networks
(TikTok, Instagram, Twitter/X, VSCO, Facebook, Threads, …) that you have access
to — for backup, offline viewing, or curation.

- **You get one command.** It handles the backend, your cookies, your settings
  and the download report.
- **You get a menu.** Run it with no arguments for a guided interface.
- **Re-runs don't duplicate.** It remembers what it already downloaded.

`gallery-dl` (300+ sites) does the actual downloading. `scrapmf` wraps it so you
don't have to learn its flags.

---

## Install

Full documentation: https://Scrap-MF.github.io/ScrapMF-Docs/

Every method puts `scrapmf` in your `$PATH`.

**Linux / macOS (one-liner):**

```bash
curl -fsSL https://raw.githubusercontent.com/Scrap-MF/ScrapMF-Rust-CLI/main/install.sh | sh
```

Downloads the latest build for your architecture, verifies its checksum, and
installs to `~/.local/bin`. Pass a version tag (`install.sh v1.0.0`), an install
directory (2nd argument), or `--gnu` for the dynamically-linked build.

**With Cargo** (needs Rust 1.88+ and a C compiler for the bundled SQLite):

```bash
# Debian/Ubuntu: sudo apt install build-essential
# Fedora:        sudo dnf install gcc
# macOS:         xcode-select --install
```

```bash
cargo install scrapmf                  # from crates.io (builds from source)
cargo binstall scrapmf                 # prebuilt binary
cargo install --git https://github.com/Scrap-MF/ScrapMF-Rust-CLI  # latest main
cargo install --path .                 # or build from this repo
```

**Windows (native binary, WSL also works):**

scrapmf ships a native Windows build (MSVC, static CRT). Download the
`.zip` from the latest release, or run:

```powershell
cargo install scrapmf
cargo binstall scrapmf
```

On Windows, Firefox cookies read directly (plain SQLite). Chrome and Brave
127+ use app-bound encryption, so automatic capture fails; use Firefox or
import a Netscape `cookies.txt` (Configuration → Cookie profiles → Import).

<details>
<summary><strong>Termux (Android)</strong></summary>

The static musl builds run natively on Android, no root required:

```bash
pkg install curl tar python
curl -fsSL https://raw.githubusercontent.com/Scrap-MF/ScrapMF-Rust-CLI/main/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"    # add this line to ~/.bashrc
```

</details>

Verify:

```bash
scrapmf --version
```

### Where it runs

| Platform | Status |
|---|---|
| Linux x86_64 / ARM64 / ARM32 | static musl + dynamic gnu |
| Linux RISC-V 64 / POWER 64 LE | dynamic gnu |
| Android (Termux) | static musl |
| Windows (native) | MSVC build; Firefox cookies read directly, Chrome/Brave 127+ needs manual import |
| Windows (WSL) | use the Linux build |
| macOS | build from source with `cargo install --path .` |

---

## First run

`scrapmf` ships its **own pinned copy of gallery-dl**, separate from any system
installation. The first time you start the menu, it offers to set this up for
you — on x86_64 it downloads the official build (~23 MB) and verifies its
checksum; on other architectures it uses `pipx` or `pip`.

Confirm with <kbd>Enter</kbd> when it asks. Afterwards:

```bash
scrapmf doctor
```

shows something like:

```
gallery-dl 1.33.0-dev found [bundled (pinned)] pinned v1.33.0-dev
```

The bundled copy never updates on its own — new pins arrive with `scrapmf`
releases, so an upstream change can never break your setup mid-archive.

---

## Use it

### The menu (recommended)

```bash
scrapmf
```

A five-item menu, each entry showing live details on the right:

| Entry | What it does |
|---|---|
| **Download content** | Pick a site, then an account. Choose posts, reels, stories, albums — whatever that account has. |
| **Configuration** | Config file, profiles (one person → many accounts), per-site settings, cookie profiles. |
| **Plugins** | Toggle optional extras. |
| **Doctor** | Checks the backend, cookies and system. Start here if something fails. |
| **Exit** | Quit. |

**Keys**

| Key | Action |
|---|---|
| <kbd>↑</kbd> <kbd>↓</kbd> | move |
| <kbd>Enter</kbd> | confirm / select |
| <kbd>Esc</kbd> | back, or cancel |
| <kbd>Ctrl</kbd>+<kbd>C</kbd> | cancel now (< 1s, even mid-download) |

### The command line

For scripts, cron jobs, or CI:

```bash
# see what would be downloaded, without downloading
scrapmf scrape "https://www.tiktok.com/@sbtn_mf" --dry-run

# actually download
scrapmf scrape "https://www.instagram.com/sbtn_mf/" --output ~/pictures/sbtn_mf
```

| Flag | Meaning |
|---|---|
| `-o, --output <PATH>` | Where to put files (default `~/scrapmf`) |
| `--cookies <FILE>` | Cookies file in Netscape `cookies.txt` format |
| `--cookies-from-browser <NAME>` | Read cookies from `chrome`, `edge`, `brave`, `firefox` |
| `--preset <NAME>` | Apply a saved preset |
| `--dry-run` | List what would be downloaded, download nothing |
| `--no-archive` | Ignore the "already downloaded" memory for this run |
| `--profile-pic-only` | Threads: just the profile picture |

If a site reports a rate limit, access denial, or account verification
requirement, ScrapMF stops that run and pauses the affected site/session across
CLI runs, tasks, and profiles. It does not automatically retry or switch
backends. Check the account directly and resolve any restriction before using
`scrapmf safety list` and `scrapmf safety resume <ID>` to resume it.
`safety list` shows a session identifier, site, reason, and timestamp, never
cookie values. `--dry-run` also contacts sites and respects these pauses.
When a provider reports `Retry-After`, ScrapMF refuses early manual resume.
After that deadline, the pause still requires explicit review and resume.

**TikTok and Threads require a plugin that supports `--stop-on-restriction`**
(including for `--dry-run`). ScrapMF checks this before contacting a site and
passes the flag on every invocation. Older installations are refused rather
than silently retrying 429/403 inside the plugin; no alternate backend is
tried automatically.
Threads 1.6.0 can populate a missing template cache with a signed-in session
and Playwright Chromium. Discovery serializes requests, stops on restrictions
and leaves the media query to the API client. DOM fallback stays disabled.
TikTok 1.7.2 runs posts and downloads sequentially in this mode.
For `gallery-dl`, ScrapMF ignores gallery-dl's implicit user configuration;
use ScrapMF site settings for explicitly selected sessions and extractor options.
The managed Python environment and recognized external Python entry points
check HTTP status and login/challenge redirects before gallery-dl's extractor
loops. Watch refuses opaque executables, including standalone binaries.
Manual runs with those binaries rely on options and reported errors.
Twitter rate-limit waits, Twitter API retries
and Facebook fallback retries are explicitly disabled.

Tasks and interactive batches queue in arrival order per site and session
source. A direct `scrapmf scrape` reports a busy session immediately. Both
respect `[general] session_interval_seconds = 2` (default) between jobs,
including ID lookups and dry runs. Set it to `0` to disable only this delay.
SQLite records completion separately from Archive. After an interrupted job,
the next owner waits a full interval. Cancelled or abandoned waiters are
removed, and a queued job checks for a pause before contacting the site.
Copies of Netscape exports with a matching supported session token also
share locks and pauses. ScrapMF browser exports with origin metadata share
the corresponding browser lock. Stable account cookies (such as `ds_user_id`,
`c_user` and `twid`) can also link different login tokens in exports.
For registered sites, a supported default browser is captured locally once
per job. The session guard and provider use the same private snapshot.
If capture fails, the job stops. For an explicit browser profile, use a
Netscape export with Watch. Sessions without matching identifiers cannot
always be linked. Only hashed identifiers are stored in the safety database.

#### Watch: recurring downloads

```sh
scrapmf watch add daily task:backup --every 86400
scrapmf watch add clips profile:friends --kinds Videos --every 7200 --notify
scrapmf watch list
scrapmf watch run --once
scrapmf watch history daily
scrapmf watch history daily --archived
scrapmf watch edit daily --every 43200 --notify true
scrapmf watch prune --days 30
scrapmf watch pause daily
scrapmf watch resume daily
scrapmf watch remove daily
```

Names accept up to 64 letters, digits, spaces, `_` and `-`. A new monitor is due immediately.
`run --once` executes due monitors once; `run` stays in the foreground.
Each monitor waits its own interval after completion (seconds, minimum 60,
default 3600). Missed cycles are not replayed. A single scheduler runs per
config directory. Pausing a monitor requests cancellation; resuming it
does not clear a session restriction. The Watch menu also manages monitors
and paused sessions. `--notify` uses `notify-send` when available.

In the TUI, choose **Watch → Add monitor** and enter a unique name (up to
64 characters, including spaces). Choose **Reuse task**, **Reuse profile**
or **Custom**. For Custom, select a site, username, content and cookie session for each
account. Add or edit accounts before continuing. Choose a preset or enter
days, hours and minutes, then choose desktop alerts (off, new files, errors,
both, or every cycle). Review and save to create `watch/NAME.toml` and the
schedule together. You can also pick an existing custom source. To change
accounts, select the monitor and **Edit accounts and content**. The source
must be idle and not shared with another monitor. Esc steps back;
Ctrl+C discards the draft. CLI `--every` still accepts seconds.

By default Watch runs up to four monitors concurrently, including workers
waiting for a session. Set `[general] watch_max_concurrent = 2` in
`config.toml` (range 1–32) and restart the scheduler to change the limit.
`run --once` drains all initially due monitors in bounded batches.

Stop older Watch services before upgrading. The first Watch database command
upgrades `watch.sqlite` in a transaction. Each monitor gets a permanent ID:
reusing a name starts a fresh history. `watch history` shows the latest 50
cycles across all monitors. `watch history NAME` shows the current monitor
(or previous records if the monitor has been removed). Use `--archived` to
see records from removed monitors and pre-upgrade `[legacy]` rows, which
cannot be reliably attributed to a particular monitor.

History is kept indefinitely by default. To delete records older than 30
days, set `watch_history_days = 30` under `[general]` and restart Watch.
Cleanup runs at scheduler startup (including `run --once`) and every 24 hours.
Set `0` to disable it. This affects cycle history only, not media or Archive.

`task:NAME` loads a saved task; `profile:NAME` uses the profile's accounts
and overrides (all content by default). For `custom:NAME`, create
`~/.config/scrapmf/watch/NAME.toml` using the task format, for example:

```toml
[[accounts.instagram]]
username = "example"
kinds = ["Posts"]
session = { source = "anonymous" }

[[accounts.twitter]]
username = "example"
kinds = ["Media"]
```

Watch reloads sources each cycle and uses the usual site settings, session
guards and Archive policy. Schedule and history are stored separately in
`watch/watch.sqlite`. History includes job counts, failure categories and
the number of distinct downloaded file paths reported and found on disk.

On Linux, `cargo install --path . --locked` installs the executable. Register
the user unit separately with the installed `scrapmf` command. Installation
alone does not start Watch. To start it now and at login:

```sh
scrapmf watch service install
scrapmf watch service enable
scrapmf watch service start
scrapmf watch service status
journalctl --user -u scrapmf-watch.service
```

`enable` and `disable` control startup at login only. Use `start` or `stop`
to change the current state. `restart` and `uninstall` are also available.
`watch unit` prints the generated unit for inspection.

The same service is available through `systemctl --user` without `sudo`:

```sh
systemctl --user status scrapmf-watch.service
systemctl --user stop scrapmf-watch.service
systemctl --user start scrapmf-watch.service
systemctl --user restart scrapmf-watch.service
```

When updating an existing installation, stop Watch first, install the new
binary, then run `scrapmf watch service install` again if its path changed.
Run `scrapmf watch list` to upgrade the database before starting the service.

More options: `-v` for progress, `-vv` for debug detail. Exit codes are `0`
success, `1` error, `2` missing subcommand, `130` cancelled with <kbd>Ctrl</kbd>+<kbd>C</kbd>.

#### JSON output

Use `--json` with `scrape` or `doctor`. Other commands reject the flag with
exit code `2` before initialization. Argument syntax errors also go to stderr
with exit code `2`; help and version output remain human-readable.

For example, to inspect a gallery without downloading:

```bash
scrapmf scrape "https://www.instagram.com/ACCOUNT/" --dry-run --json
```

Replace `ACCOUNT` with the account name. Scrape writes one JSON document to
stdout, including on validation failure, backend failure, or cancellation.
Progress and diagnostics use stderr.

The document includes `schema_version` (`1`), `status`, `exit_code`,
`success_count`, `failed`, `skipped`, `challenge_failures`, `files`,
`integrity`, `diagnostics`, and `error`. Existing clients can ignore additional
fields. Status values are `success` (exit `0`), `partial` or `failed` (exit `1`),
and `cancelled` (exit `130`). Reported files remain in the document if a backend
fails after producing them.

`integrity` includes a checked-file count and issues with a path, kind, and
recommended remedy. Incomplete files or unreadable media make the run partial;
an HEVC compatibility warning alone does not. These checks are heuristics, not
a guarantee that every media file can be decoded.

Rejected configuration layers appear in diagnostics with their path and cause,
without their source contents. Fix invalid site or preset layers before automatic
selection; ScrapMF does not silently replace them with defaults. A valid explicit
`--preset` can select an unaffected entry when rejected layers have known names.
Bare domain patterns match the URL's host, not query text or lookalike domains.
URL patterns match the host and path-component prefix. Automatic selection uses
the longest matching pattern, with the entry name as a stable tie-breaker.
Configuration directory traversal does not follow nested directory symlinks and
is limited to 32 levels and 4,096 entries; layered TOML files are limited to 1 MiB.

---

## Logged-in content

Most of what you probably want sits behind a login. Point `scrapmf` at your
cookies:

```bash
# read straight from a desktop browser
scrapmf scrape "https://www.instagram.com/sbtn_mf/" --cookies-from-browser brave
```

In the menu, **Configuration → cookie profiles** does the same thing and saves it
for next time. `scrapmf` stores cookies at `0600` and never logs them.

> **Android:** `--cookies-from-browser` cannot work in Termux — browsers keep
> cookie databases in app-private storage that Termux cannot read without root.
> That is an Android limit, not a scrapmf limitation. Export `cookies.txt` with
> a Firefox extension instead, copy it into `~/.config/scrapmf/cookies/`, and
> use `--cookies`.

### Android / Termux cookie workflow

The companion Firefox extension **ElDevoraCucas**
([Scrap-MF/ElDevoraCucasMF](https://github.com/Scrap-MF/ElDevoraCucasMF))
exports a Netscape `cookies.txt` for Instagram, TikTok, Twitter/X, VSCO,
Threads and Facebook straight from a logged-in Firefox session.

1. Install the extension in **Firefox for Android**. The simplest route is
   Firefox Nightly with `xpinstall.signatures.required` set to `false`: copy
   `ElDevoraCucasMF.xpi` to the phone (USB, cloud, email), open it in Firefox,
   and accept the warnings. AMO listing is coming and will not need this step.
2. Log in to the sites you want inside Firefox.
3. Open the extension popup, tick the networks, and download `cookies.txt`.
4. Copy the file into Termux's config dir:

   ```bash
   termux-setup-storage   # once per fresh install
   cp ~/storage/downloads/cookies.txt ~/.config/scrapmf/cookies/android.txt
   scrapmf scrape "https://www.instagram.com/sbtn_mf/" \
     --cookies ~/.config/scrapmf/cookies/android.txt
   ```

Firefox writes downloads to `~/storage/downloads`, which Termux reaches through
the symlink that `termux-setup-storage` creates. scrapmf reads the file you hand
it and does not refresh it — re-export when the session expires.

> Cookie files are account credentials. Never commit or share them.

---

## What happens after a download

Interactive batches and Watch previews group jobs as a tree: saved task or
profile → site → account → content, with direct links shown by their own
label. A complete **All** selection for Threads or TikTok runs once in the
plugin's native mode without content-selection flags, so files follow the
plugin's own layout rather than separate photos, videos and profile folders.
Partial selections keep those content-specific folders.

At the end of every run you get a short report:

```
✔ 31 files · quality: 1080x1920 avc1 ×28, 720x1280 hvc1 ×3
```

It flags incomplete downloads and stray `.part` files. If a site's anti-bot
system quietly swallowed some posts, it tells you how many and how to fix it —
usually by refreshing your browser session.

**Re-runs skip what you already have.** Every downloaded item is recorded in a
plain-text file you own:

```
~/.config/scrapmf/archive/instagram/sbtn_mf.jsonl
```

Run it again next month and only the new posts are fetched. Copy the `archive/`
folder between machines and the memory comes with it. Turn it off with
`--no-archive`.

---

## When something goes wrong

Run `scrapmf doctor` first — it reports the backend version, cookie
availability and system details in one screen.

| Symptom | Fix |
|---|---|
| `gallery-dl not found` | Restart `scrapmf` and accept the setup offer, or run `scrapmf setup` |
| Posts are private / empty | Log in to the site in your browser, then re-capture cookies |
| `HTTP Error 429` (rate limited) | `scrapmf` waits and retries automatically (60s, then 120s). Slower than that: add a preset with a higher rate limit. |
| Interrupted download | Just run it again — completed files are kept and skipped |
| Interactive menu renders wrong | Use a terminal with true colour support |
| Instagram reels/stories fail (`NotFoundError`) | Refresh cookies (Configuration → Cookie profiles → Refresh); posts work but reels/stories need a fresher session. Try `https://www.instagram.com/id:<ds_user_id>/reels/` or export fresh cookies with ElDevoraCucas. If it persists, gallery-dl 1.32.17 has an upstream bug fixed only in dev: install dev gallery-dl and set `SCRAPMF_GALLERY_DL` or `backend.gallery_dl_path` (see docs). |

Config lives in `~/.config/scrapmf/config.toml` (created on first run):

```toml
[general]
output_dir = "~/scrapmf"
```

```bash
scrapmf config path    # where the config file is
scrapmf config edit    # open it in $EDITOR
scrapmf config list    # print the current settings
```

---

## Scope & disclaimer

- **Personal archiving only.** Use this on content "you have the right" to access.
  You are responsible for following each site's Terms of Service and local
  copyright law.
- **No paywall bypass.** `scrapmf` implements no extractors of its own; it calls
  gallery-dl exactly as upstream ships it.
- **Not affiliated** with any of the supported sites or with gallery-dl.

---

## License

`GPL-3.0-only` — see [`LICENSE`](LICENSE).

## Acknowledgements

Built on [gallery-dl](https://github.com/mikf/gallery-dl) by mikf and
contributors. Not affiliated.

---

Created by **mfapplications** ([@sbtn_mf](https://www.instagram.com/sbtn_mf)).

---

## Support

If you find scrapmf useful, you can support its development:

[![Ko-fi](https://ko-fi.com/img/githubbutton_sm.svg)](https://ko-fi.com/mfapplications)

- Ko-fi: https://ko-fi.com/mfapplications
