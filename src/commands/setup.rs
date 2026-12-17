use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};

use crate::application::backend;
use crate::{config, output};

/// `scrapmf setup` — install the bundled pinned gallery-dl.
///
/// The managed copy lives in `$XDG_DATA_HOME/scrapmf/bin/` and is frozen at
/// [`GALLERY_DL_PIN`]: it never updates on its own and never touches the
/// user's system gallery-dl. Upgrades happen only by upgrading scrapmf (which
/// ships a new pin) and re-running this command.
pub fn run(yes: bool) -> Result<()> {
    let source = backend::resolve(
        config::load()
            .unwrap_or_default()
            .backend
            .gallery_dl_path
            .clone(),
    );
    if let backend::Source::Managed(p) = &source {
        let installed = installed_version(p);
        if installed.as_deref() == Some(&backend::gallery_dl_pin()) {
            output::print_success(&crate::i18n::tf(
                "setup_bundled_gdl_already_installed",
                &[("path", &p.display().to_string())],
            ));
            // Still continue: yt-dlp (standalone/venv) may be missing or stale.
        } else {
            // The file exists but is not the pinned build. Previously this branch
            // returned unconditionally, so a new pin could never reach anyone who
            // had already installed a backend once: `setup` reported "already
            // installed" while the binary on disk was the old version. A user who
            // bumped the pin got a scraper still wired to a gallery-dl too old for
            // the site's current API, with no error anywhere to say so.
            let (installed_str, kind) = match installed {
                Some(v) => (v, "older"),
                None => ("unreadable".to_string(), "unknown"),
            };
            output::print_info(&crate::i18n::tf(
                "setup_installed_gdl_version",
                &[
                    ("installed", &installed_str),
                    ("pin", &backend::gallery_dl_pin()),
                ],
            ));
            output::print_info(&crate::i18n::tf(
                "setup_replacing_managed_copy",
                &[("kind", kind)],
            ));
        }
    }
    output::print_info(&crate::i18n::tf(
        "setup_current_resolution",
        &[(
            "value",
            &match &source {
                backend::Source::Missing => crate::i18n::t("setup_no_gallery_dl_found"),
                s => format!(
                    "{} ({})",
                    s.path().unwrap_or(std::path::Path::new("?")).display(),
                    s.label()
                ),
            },
        )],
    ));

    // Dev pins have no official standalone build → always install from source.
    // x86_64 has an official standalone build → direct managed install.
    // Every other desktop arch has none (Termux/ARM handled below); Windows
    // x86_64 DOES have one (gallery-dl.exe).
    let gd_result = if backend::is_dev_pin() {
        install_via_python(yes)
    } else {
        install_managed_venv(yes)
    };

    gd_result?;
    // Also ensure the managed (pinned) yt-dlp backend is present so gallery-dl's
    // ytdl fallback never depends on a system-wide yt-dlp.
    install_yt_dlp_managed(yes)
}

/// One candidate installer for the pinned gallery-dl on non-x86_64 hosts.
struct PipInstaller {
    /// Display name for messages.
    label: &'static str,
    /// argv[] used to invoke it (binary + leading args before "install").
    argv_prefix: &'static [&'static str],
}

/// Detect usable installers, best first: pipx keeps the version frozen in an
/// isolated env; python3 -m pip is the universal fallback (Termux, venvs…).
fn detect_installers() -> Vec<PipInstaller> {
    detect_installers_with(|name| which::which(name).is_ok())
}

fn detect_installers_with(mut exists: impl FnMut(&str) -> bool) -> Vec<PipInstaller> {
    let mut out = Vec::new();
    if exists("pipx") {
        out.push(PipInstaller {
            label: "pipx",
            argv_prefix: &["pipx"],
        });
    }
    for python in ["python3", "python"] {
        if exists(python) {
            out.push(PipInstaller {
                label: "pip",
                argv_prefix: if python == "python3" {
                    &["python3", "-m", "pip"]
                } else {
                    &["python", "-m", "pip"]
                },
            });
            break;
        }
    }
    out
}

fn is_termux() -> bool {
    std::env::var_os("TERMUX_VERSION").is_some()
        || std::env::var_os("PREFIX").is_some_and(|p| p.to_string_lossy().contains("com.termux"))
}

/// Offer and run a pinned gallery-dl install through pipx/pip. The installed
/// binary lands on $PATH, so backend resolution picks it up as
/// Source::System ("NOT pinned" — the user must resist upgrading it).
fn install_via_python(yes: bool) -> Result<()> {
    let pin = backend::gallery_dl_pin();
    let candidates = detect_installers();
    if candidates.is_empty() {
        print_python_fallback();
        anyhow::bail!("no usable pip installer found");
    }

    let (spec, label) = if backend::is_dev_pin() {
        (
            format!(
                "gallery-dl @ git+https://codeberg.org/mikf/gallery-dl.git@{}",
                backend::GALLERY_DL_GIT_REF
            ),
            "dev",
        )
    } else {
        (format!("gallery-dl=={pin}"), "pinned")
    };

    output::print_info(&crate::i18n::tf(
        "setup_installing_via_python",
        &[
            ("label", label),
            ("pin", &pin),
            ("arch", std::env::consts::ARCH),
        ],
    ));
    let choice = &candidates[0];
    let mut cmd = String::new();
    for (i, part) in choice.argv_prefix.iter().enumerate() {
        if i > 0 {
            cmd.push(' ');
        }
        cmd.push_str(part);
    }
    cmd.push_str(&format!(" install {spec}"));
    println!("{}", crate::i18n::tf("setup_run_command", &[("cmd", &cmd)]));

    if !yes && !confirm("Run this now?") {
        println!("{}", crate::i18n::t("cancelled_run_manually"));
        anyhow::bail!("gallery-dl installation cancelled");
    }

    let bin = choice.argv_prefix[0];
    let mut argv: Vec<std::ffi::OsString> = choice.argv_prefix[1..]
        .iter()
        .map(std::ffi::OsString::from)
        .collect();
    argv.extend([std::ffi::OsString::from("install")]);
    // pipx refuses to overwrite an existing install unless --force is given.
    #[cfg(unix)]
    if choice.label == "pipx" {
        argv.push(std::ffi::OsString::from("--force"));
    }
    argv.push(std::ffi::OsString::from(spec));
    // secretstorage is needed to decrypt v11 browser cookies (Brave/Chrome).
    // It is an optional dependency of gallery-dl; install it explicitly so
    // cookie-based scraping works out of the box. pip can install several
    // packages in one invocation; pipx cannot (it treats each as an app), so
    // for pipx we inject it afterwards.
    #[cfg(unix)]
    if choice.label == "pip" {
        argv.push(std::ffi::OsString::from("secretstorage"));
    }
    let mut command = std::process::Command::new(bin);
    command.args(&argv);
    match crate::process::Executor::capture_with_policy(
        &mut command,
        crate::process::ProcessLimits::installation(),
    ) {
        Ok(out) if out.status.success() => {}
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let stderr = stderr.lines().rev().take(10).collect::<Vec<_>>();
            let stderr = stderr.into_iter().rev().collect::<Vec<_>>().join("\n");
            output::print_error(&crate::i18n::tf(
                "setup_install_failed",
                &[("label", choice.label), ("stderr", stderr.trim())],
            ));
            print_python_fallback();
            anyhow::bail!("{} installation failed", choice.label);
        }
        Err(e) => {
            output::print_error(&crate::i18n::tf(
                "setup_could_not_launch",
                &[("label", choice.label), ("e", &e.to_string())],
            ));
            print_python_fallback();
            return Err(e).context(format!("could not launch {} installer", choice.label));
        }
    }
    // pipx cannot install a library as an app, so inject secretstorage into
    // the gallery-dl venv after the main install. Best-effort: a failure here
    // only means cookies may be partially decrypted, not a broken backend.
    #[cfg(unix)]
    if choice.label == "pipx" {
        let mut command = std::process::Command::new("pipx");
        command.args([
            std::ffi::OsString::from("runpip"),
            std::ffi::OsString::from("gallery-dl"),
            std::ffi::OsString::from("install"),
            std::ffi::OsString::from("secretstorage"),
        ]);
        let _ = crate::process::Executor::capture_with_policy(
            &mut command,
            crate::process::ProcessLimits::installation(),
        );
    }
    verify_system_install()
}

/// Post-install sanity check: the binary must be on $PATH now.
fn verify_system_install() -> Result<()> {
    match crate::application::backend::resolve(None) {
        source @ (crate::application::backend::Source::System(_)
        | crate::application::backend::Source::Env(_)) => {
            let Some(path) = source.path() else {
                anyhow::bail!("installed gallery-dl has no executable path");
            };
            let v = verify_installed_binary(path, &backend::gallery_dl_pin())?;
            output::print_success(&crate::i18n::tf(
                "setup_gdl_verified",
                &[("v", &v), ("path", &path.display().to_string())],
            ));
            output::print_note(&crate::i18n::t("setup_installed_via_pip_note"));
        }
        _ => {
            output::print_note(&crate::i18n::t("setup_not_on_path"));
            anyhow::bail!("installed gallery-dl was not found on PATH");
        }
    }
    Ok(())
}

fn verify_installed_binary(path: &Path, expected: &str) -> Result<String> {
    let out = crate::process::Executor::run_capturing(
        &path.to_string_lossy(),
        &[std::ffi::OsString::from("--version")],
    )
    .with_context(|| format!("could not run {} --version", path.display()))?;
    anyhow::ensure!(
        out.status.success(),
        "{} --version failed: {}",
        path.display(),
        out.status
    );
    let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let found = version.split_whitespace().next().unwrap_or_default();
    anyhow::ensure!(!found.is_empty(), "{} returned no version", path.display());
    anyhow::ensure!(
        found == expected,
        "installed gallery-dl version mismatch: expected {expected}, got {found}"
    );
    Ok(version)
}

fn print_python_fallback() {
    let pin = backend::gallery_dl_pin();
    if backend::use_python_backend() || backend::is_dev_pin() {
        output::print_note(&crate::i18n::t("setup_no_pip_python_first"));
        println!("  # Termux:");
        println!("  pkg install python git");
        println!("  # other:");
        println!(
            "  python3 -m pip install git+https://codeberg.org/mikf/gallery-dl.git@{}",
            backend::GALLERY_DL_GIT_REF
        );
        return;
    }
    if is_termux() {
        output::print_note(&crate::i18n::t("setup_no_pip_termux"));
        println!("  pkg install python");
        println!("  python3 -m pip install gallery-dl=={pin}");
    } else {
        output::print_note(&crate::i18n::t("setup_no_pip_pipx"));
        println!("  pipx install gallery-dl=={pin}");
        println!("  # or:");
        println!("  python3 -m pip install gallery-dl=={pin}");
    }
    output::print_info(&crate::i18n::t("setup_pipx_never_upgrades"));
}

/// Install gallery-dl into a ScrapMF-managed Python venv.
///
/// This creates an isolated venv under `$XDG_DATA_HOME/scrapmf/venv` and
/// installs the pinned gallery-dl version into it. The venv uses the host's
/// Python (modern OpenSSL), so the resulting binary has a TLS fingerprint
/// that passes Cloudflare's checks.
fn install_managed_venv(yes: bool) -> Result<()> {
    let venv = backend::managed_venv_dir().context("cannot determine data directory")?;
    let python = if cfg!(windows) { "python" } else { "python3" };
    let venv_python = if cfg!(windows) {
        venv.join("Scripts").join("python.exe")
    } else {
        venv.join("bin").join("python3")
    };
    let venv_gdl = if cfg!(windows) {
        venv.join("Scripts").join("gallery-dl.exe")
    } else {
        venv.join("bin").join("gallery-dl")
    };

    if venv_gdl.is_file() {
        let installed = installed_version(&venv_gdl);
        let yt_installed = installed_yt_dlp_version(&venv);
        if installed.as_deref() == Some(&backend::gallery_dl_pin())
            && yt_installed.as_deref() == Some(backend::YT_DLP_PIN)
        {
            output::print_success(&crate::i18n::tf(
                "setup_managed_venv_already_installed",
                &[("path", &venv_gdl.display().to_string())],
            ));
            return Ok(());
        }
        if installed.as_deref() == Some(&backend::gallery_dl_pin()) {
            // gallery-dl is fine; only the pinned yt-dlp is missing/mismatched.
            output::print_info(&crate::i18n::tf(
                "setup_installing_ytdlp",
                &[("pin", backend::YT_DLP_PIN)],
            ));
            if !yes && !confirm("Install pinned yt-dlp into the managed venv now?") {
                println!("{}", crate::i18n::t("cancelled"));
                anyhow::bail!("setup cancelled by user");
            }
            run_setup_command(
                &venv_python,
                &[
                    "-m".into(),
                    "pip".into(),
                    "install".into(),
                    "--quiet".into(),
                    format!("yt-dlp=={}", backend::YT_DLP_PIN).into(),
                ],
                &format!("pip install yt-dlp in {}", venv.display()),
            )?;
            anyhow::ensure!(
                installed_yt_dlp_version(&venv).as_deref() == Some(backend::YT_DLP_PIN),
                "yt-dlp installation did not produce the pinned executable"
            );
            output::print_success(&crate::i18n::tf(
                "setup_managed_gdl_ready",
                &[
                    ("pin", &backend::gallery_dl_pin()),
                    ("path", &venv_gdl.display().to_string()),
                ],
            ));
            return Ok(());
        }
        // Existing venv is a different (older) version: fall through and
        // reinstall instead of freezing the stale backend in place.
        output::print_info(&crate::i18n::tf(
            "setup_installed_gdl_version",
            &[
                (
                    "installed",
                    &installed.unwrap_or_else(|| "unreadable".to_string()),
                ),
                ("pin", &backend::gallery_dl_pin()),
            ],
        ));
    }

    std::fs::create_dir_all(&venv).with_context(|| format!("create {}", venv.display()))?;
    crate::config::restrict_perms(&venv, true);

    println!(
        "{}",
        crate::i18n::tf(
            "setup_creating_venv",
            &[("path", &venv.display().to_string())]
        )
    );
    if !yes && !confirm("Create venv and install gallery-dl now?") {
        println!("{}", crate::i18n::t("cancelled"));
        anyhow::bail!("setup cancelled by user");
    }

    run_setup_command(
        python,
        &["-m".into(), "venv".into(), venv.as_os_str().to_owned()],
        &format!("create venv at {}", venv.display()),
    )
    .map_err(|_| anyhow::anyhow!("{}", crate::i18n::t("setup_failed_create_venv")))?;

    let pin = backend::gallery_dl_pin();
    let spec = format!("gallery-dl=={pin}");
    println!(
        "{}",
        crate::i18n::tf("setup_installing_into_venv", &[("pin", &pin)])
    );
    let mut install_args = vec![
        "-m".to_string(),
        "pip".to_string(),
        "install".to_string(),
        "--quiet".to_string(),
        spec.clone(),
    ];
    // secretstorage is needed to decrypt v11 browser cookies (Brave/Chrome).
    #[cfg(unix)]
    install_args.push("secretstorage".to_string());
    // yt-dlp is needed by gallery-dl's ytdl downloader fallback (Instagram
    // stories/reels, etc.). Installing it into the same venv makes
    // `import yt_dlp` succeed instead of printing
    // "[downloader.ytdl][error] Cannot import yt-dlp or youtube-dl".
    install_args.push(format!("yt-dlp=={}", backend::YT_DLP_PIN));
    run_setup_command(
        &venv_python,
        &install_args.into_iter().map(Into::into).collect::<Vec<_>>(),
        &format!("pip install in {}", venv.display()),
    )
    .map_err(|_| anyhow::anyhow!("{}", crate::i18n::t("setup_failed_install_venv")))?;

    anyhow::ensure!(
        venv_gdl.is_file(),
        "{}",
        crate::i18n::t("setup_venv_no_binary")
    );
    verify_installed_binary(&venv_gdl, &pin)?;
    anyhow::ensure!(
        installed_yt_dlp_version(&venv).as_deref() == Some(backend::YT_DLP_PIN),
        "yt-dlp installation did not produce the pinned executable"
    );
    output::print_success(&crate::i18n::tf(
        "setup_managed_gdl_ready",
        &[("pin", &pin), ("path", &venv_gdl.display().to_string())],
    ));
    Ok(())
}

fn yt_dlp_binary_is_current(path: &Path) -> bool {
    installed_version(path).as_deref() == Some(crate::application::backend::YT_DLP_PIN)
}

fn needs_setup(cfg: &config::Config) -> bool {
    let source = backend::resolve(cfg.backend.gallery_dl_path.clone());
    match source {
        backend::Source::Managed(p) => {
            let gd_ready = installed_version(&p).as_deref() == Some(&backend::gallery_dl_pin());
            let ytdlp_ready =
                backend::yt_dlp_managed_path().is_some_and(|p| yt_dlp_binary_is_current(&p));
            !(gd_ready && ytdlp_ready)
        }
        // Explicit override or system binary: do not force managed setup.
        backend::Source::Env(_) | backend::Source::Config(_) | backend::Source::System(_) => false,
        backend::Source::Missing => true,
    }
}

pub fn setup_needed() -> bool {
    let cfg = config::load().unwrap_or_default();
    needs_setup(&cfg)
}

fn verify_downloaded_yt_dlp(asset_path: &Path, sums_text: &str, asset: &str) -> Result<()> {
    let expected = crate::application::backend::extract_sha256_for(sums_text, asset)
        .ok_or_else(|| anyhow::anyhow!("missing SHA256 for {asset} in yt-dlp release checksums"))?;
    let actual = sha256_file(asset_path)?;
    if actual != expected {
        anyhow::bail!("yt-dlp checksum mismatch for {asset}: expected {expected}, got {actual}");
    }
    let installed = installed_version(asset_path);
    if installed.as_deref() != Some(crate::application::backend::YT_DLP_PIN) {
        anyhow::bail!(
            "downloaded yt-dlp version mismatch: expected {}, got {}",
            crate::application::backend::YT_DLP_PIN,
            installed.unwrap_or_else(|| "unreadable".to_string())
        );
    }
    Ok(())
}

/// Install the pinned yt-dlp standalone binary into the managed dir.
fn install_yt_dlp_managed(yes: bool) -> Result<()> {
    use crate::application::backend;
    let dir = backend::managed_dir().context("cannot determine data directory")?;
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    crate::config::restrict_perms(&dir, true);
    let asset = backend::yt_dlp_asset();
    let target = dir.join(asset);
    if target.is_file() {
        if yt_dlp_binary_is_current(&target) {
            output::print_success(&crate::i18n::tf(
                "setup_ytdlp_already_installed",
                &[("path", &target.display().to_string())],
            ));
            return Ok(());
        }
        let installed = installed_version(&target);
        output::print_info(&crate::i18n::tf(
            "setup_installed_gdl_version",
            &[
                (
                    "installed",
                    &installed.unwrap_or_else(|| "unreadable".to_string()),
                ),
                ("pin", backend::YT_DLP_PIN),
            ],
        ));
        // Obsolete or unreadable managed binary: replace it below.
    }
    let url = format!("{}/{}", backend::yt_dlp_release_base_url(), asset);
    let sums_url = format!("{}/SHA2-256SUMS", backend::yt_dlp_release_base_url());
    println!(
        "{}",
        crate::i18n::tf("setup_installing_ytdlp", &[("pin", backend::YT_DLP_PIN)])
    );
    if !yes
        && !confirm(&crate::i18n::tf(
            "setup_download_ytdlp_now",
            &[("pin", backend::YT_DLP_PIN)],
        ))
    {
        println!("{}", crate::i18n::t("cancelled"));
        anyhow::bail!("setup cancelled by user");
    }
    let work = dir.join(format!(".setup-ytdlp-{}", std::process::id()));
    std::fs::create_dir_all(&work)?;
    crate::config::restrict_perms(&work, true);
    let asset_path = work.join(asset);
    let sums_path = work.join("SHA2-256SUMS");
    fetch(&asset_path, &url)?;
    fetch(&sums_path, &sums_url)?;
    let sums = std::fs::read_to_string(&sums_path)
        .with_context(|| format!("read {}", sums_path.display()))?;
    make_executable(&asset_path)?;
    verify_downloaded_yt_dlp(&asset_path, &sums, asset)?;
    if target.exists() {
        std::fs::remove_file(&target)
            .with_context(|| format!("remove obsolete {}", target.display()))?;
    }
    std::fs::rename(&asset_path, &target)
        .with_context(|| format!("move into {}", target.display()))?;
    let _ = std::fs::remove_dir_all(&work);
    output::print_success(&crate::i18n::tf(
        "setup_ytdlp_ready",
        &[("path", &target.display().to_string())],
    ));
    Ok(())
}

/// Version string reported by an installed gallery-dl binary, if it answers.
///
/// `None` means "could not ask" — a missing file, a binary that will not run,
/// or output that does not start with a version-looking token. Callers treat
/// that as "not the pinned build" and reinstall, which is the safe direction:
/// a failed probe must never freeze a stale backend in place.
fn installed_version(path: &Path) -> Option<String> {
    let out = crate::process::Executor::run_capturing(
        &path.to_string_lossy(),
        &[std::ffi::OsString::from("--version")],
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    // "1.32.9" or "1.32.9\n..." — take the first whitespace-delimited token.
    let token = text.split_whitespace().next()?.to_string();
    token
        .starts_with(|c: char| c.is_ascii_digit())
        .then_some(token)
}

/// Version reported by the yt-dlp binary inside a managed venv.
fn installed_yt_dlp_version(venv: &Path) -> Option<String> {
    let bin = if cfg!(windows) {
        venv.join("Scripts").join("yt-dlp.exe")
    } else {
        venv.join("bin").join("yt-dlp")
    };
    installed_version(&bin)
}

/// First-run interactive offer: called from main before entering interactive
/// mode. Never prompts outside a TTY; respects auto_install_backends.
pub fn offer_if_missing() {
    use std::io::IsTerminal;
    let cfg = config::load().unwrap_or_default();
    if !cfg.backend.auto_install_backends || !std::io::stdin().is_terminal() {
        return;
    }
    if !needs_setup(&cfg) {
        return;
    }

    output::print_info(&crate::i18n::t("setup_welcome"));
    output::print_note(&crate::i18n::t("setup_welcome_detail"));
    if !confirm(&crate::i18n::t("setup_welcome_prompt")) {
        output::print_note(&crate::i18n::t("setup_welcome_skipped"));
        return;
    }
    if let Err(e) = run(true) {
        output::print_error(&format!("{e:#}"));
        output::print_note(&crate::i18n::t("setup_welcome_retry_hint"));
    }
}

fn echo_step(msg: &str) {
    println!("→ {msg}");
}

fn run_setup_command(
    binary: impl AsRef<std::ffi::OsStr>,
    args: &[std::ffi::OsString],
    context: &str,
) -> Result<()> {
    let binary = binary.as_ref().to_string_lossy();
    let status = crate::process::Executor::run_inherited_checked_with_limits(
        &binary,
        args,
        crate::process::ProcessLimits::installation(),
    )
    .with_context(|| context.to_string())?;
    anyhow::ensure!(status.success(), "{context}: {status}");
    Ok(())
}

fn fetch(dest: &Path, url: &str) -> Result<()> {
    echo_step(&crate::i18n::tf("setup_downloading", &[("url", url)]));
    if command_exists("curl") {
        run_setup_command(
            "curl",
            &[
                "-fsSL".into(),
                "-o".into(),
                dest.as_os_str().to_owned(),
                url.into(),
            ],
            "launch curl",
        )?;
    } else if command_exists("wget") {
        run_setup_command(
            "wget",
            &["-qO".into(), dest.as_os_str().to_owned(), url.into()],
            "launch wget",
        )?;
    } else {
        anyhow::bail!("{}", crate::i18n::t("setup_curl_wget_required"));
    }
    Ok(())
}

fn sha256_file(path: &Path) -> Result<String> {
    use sha2::Digest as _;
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let mut hasher = sha2::Sha256::new();
    hasher.update(&bytes);
    Ok(format!("{:x}", hasher.finalize()))
}

/// Compute SHA-256 in Rust — no external tools needed, works on Windows too.
fn make_executable(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perm = std::fs::metadata(path)?.permissions();
        perm.set_mode(0o755);
        std::fs::set_permissions(path, perm)?;
    }
    Ok(())
}

fn command_exists(cmd: &str) -> bool {
    which::which(cmd).is_ok()
}

fn confirm(question: &str) -> bool {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        // Non-interactive: never escalate or download without explicit --yes
        output::print_note(&crate::i18n::tf(
            "setup_question_yes",
            &[("question", question)],
        ));
        return false;
    }
    print!("{question} [Y/n] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    matches!(answer.trim(), "" | "y" | "Y" | "yes" | "Yes")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// Installer detection must always return candidates in priority order:
    /// pipx (frozen env) before plain pip. On CI/dev machines at least one of
    /// the two exists; if none does, the list is simply empty.
    #[test]
    fn detect_installers_prefers_pipx_over_pip() {
        let found = detect_installers();
        if found.len() >= 2 {
            assert_eq!(found[0].label, "pipx");
            assert_eq!(found[1].label, "pip");
        }
    }

    #[test]
    fn detect_installers_argv_ends_before_install_subcommand() {
        for c in detect_installers() {
            assert!(!c.argv_prefix.contains(&"install"));
            assert!(!c.argv_prefix.is_empty());
        }
    }

    #[test]
    fn detects_and_uses_python_interpreter_that_exists() {
        let installers = detect_installers_with(|name| name == "python");
        let pip = installers
            .iter()
            .find(|installer| installer.label == "pip")
            .expect("python pip candidate");
        assert_eq!(pip.argv_prefix, &["python", "-m", "pip"]);
    }

    #[test]
    fn no_interpreter_is_not_reported_as_a_pip_candidate() {
        assert!(detect_installers_with(|_| false).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn verification_rejects_successful_command_without_installing_backend() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let binary = dir.path().join("gallery-dl");
        std::fs::write(&binary, "#!/bin/sh\nexit 0\n").expect("write fake");
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        let error = verify_installed_binary(&binary, &backend::gallery_dl_pin())
            .expect_err("empty version must fail");
        assert!(error.to_string().contains("no version"));
    }

    #[cfg(unix)]
    #[test]
    fn verification_rejects_wrong_version_and_nonzero_probe() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let binary = dir.path().join("gallery-dl");
        std::fs::write(&binary, "#!/bin/sh\necho 1.0.0\n").expect("write fake");
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        let error = verify_installed_binary(&binary, &backend::gallery_dl_pin())
            .expect_err("wrong version must fail");
        assert!(error.to_string().contains("version mismatch"));

        std::fs::write(&binary, "#!/bin/sh\necho 1.0.0\nexit 1\n").expect("write failing fake");
        let error = verify_installed_binary(&binary, &backend::gallery_dl_pin())
            .expect_err("nonzero probe must fail");
        assert!(format!("{error:#}").contains("failed"));
    }

    #[test]
    fn pip_command_string_matches_detected_prefix() {
        for c in detect_installers() {
            let mut cmd = c.argv_prefix.join(" ");
            cmd.push_str(&format!(
                " install gallery-dl=={}",
                backend::gallery_dl_pin()
            ));
            assert!(cmd.starts_with(c.argv_prefix[0]));
            assert!(cmd.ends_with(&backend::gallery_dl_pin()));
            assert!(!cmd.contains(';'));
        }
    }

    #[test]
    fn sha256_file_matches_known_digest() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("asset.bin");
        std::fs::write(&path, b"scrapmf").expect("write");
        let digest = sha256_file(&path).expect("sha256");
        let expected = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(b"scrapmf"));
        assert_eq!(digest, expected);
    }

    #[cfg(unix)]
    #[test]
    fn installed_yt_dlp_version_reads_venv_binary() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let bin_dir = dir.path().join("bin");
        std::fs::create_dir_all(&bin_dir).expect("mkdir");
        let bin = bin_dir.join("yt-dlp");
        std::fs::write(&bin, "#!/bin/sh\necho 2026.10.26\n").expect("write");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert_eq!(
            installed_yt_dlp_version(dir.path()).as_deref(),
            Some("2026.10.26")
        );
    }

    #[cfg(unix)]
    #[test]
    fn installed_yt_dlp_version_rejects_unreadable_binary() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(installed_yt_dlp_version(dir.path()), None);
    }

    #[cfg(unix)]
    #[test]
    fn installed_version_rejects_binary_that_exits_unsuccessfully() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let binary = dir.path().join("gallery-dl");
        std::fs::write(
            &binary,
            format!("#!/bin/sh\necho {}\nexit 1\n", backend::gallery_dl_pin()),
        )
        .expect("write fake");
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        assert_eq!(installed_version(&binary), None);
    }

    #[cfg(unix)]
    #[test]
    fn yt_dlp_binary_is_current_rejects_obsolete_version() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("yt-dlp");
        std::fs::write(&bin, "#!/bin/sh\necho 2020.01.01\n").expect("write");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(!yt_dlp_binary_is_current(&bin));
    }

    #[cfg(unix)]
    #[test]
    fn yt_dlp_binary_is_current_accepts_pin() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("yt-dlp");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\necho {}\n",
                crate::application::backend::YT_DLP_PIN
            ),
        )
        .expect("write");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(yt_dlp_binary_is_current(&bin));
    }

    #[cfg(unix)]
    #[test]
    fn verify_downloaded_yt_dlp_rejects_checksum_mismatch() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("yt-dlp");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\necho {}\n",
                crate::application::backend::YT_DLP_PIN
            ),
        )
        .expect("write");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let sums = format!("{}  yt-dlp\n", "0".repeat(64));
        let err = verify_downloaded_yt_dlp(&bin, &sums, "yt-dlp").expect_err("must fail");
        assert!(err.to_string().contains("checksum mismatch"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn verify_downloaded_yt_dlp_rejects_missing_checksum_entry() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("yt-dlp");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\necho {}\n",
                crate::application::backend::YT_DLP_PIN
            ),
        )
        .expect("write");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let err = verify_downloaded_yt_dlp(&bin, "not-a-checksum-line\n", "yt-dlp")
            .expect_err("must fail");
        assert!(err.to_string().contains("missing SHA256"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn verify_downloaded_yt_dlp_rejects_version_mismatch() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("yt-dlp");
        std::fs::write(&bin, "#!/bin/sh\necho 2020.01.01\n").expect("write");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let digest = sha256_file(&bin).expect("digest");
        let sums = format!("{digest}  yt-dlp\n");
        let err = verify_downloaded_yt_dlp(&bin, &sums, "yt-dlp").expect_err("must fail");
        assert!(err.to_string().contains("version mismatch"));
    }

    #[cfg(unix)]
    #[test]
    fn verify_downloaded_yt_dlp_accepts_matching_checksum_and_pin() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("yt-dlp");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\necho {}\n",
                crate::application::backend::YT_DLP_PIN
            ),
        )
        .expect("write");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let digest = sha256_file(&bin).expect("digest");
        let sums = format!("{digest}  yt-dlp\n");
        verify_downloaded_yt_dlp(&bin, &sums, "yt-dlp").expect("must pass");
    }
}
