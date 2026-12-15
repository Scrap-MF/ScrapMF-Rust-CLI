use super::ScrapeHooks;
use super::diagnostics::{is_challenge_exhausted_line, is_cookie_noise, is_edge_block};
use super::models::ScrapeRequest;
use super::routing::{backend_for_url, provider_for_backend};
use super::service::apply_sub_url_overrides;
use crate::sites::registry::BackendKind;

pub(super) fn run_one_sub_scrape(
    req: &ScrapeRequest,
    url: &str,
    dry_run: bool,
    hooks: Option<&mut ScrapeHooks>,
    abort: &std::sync::atomic::AtomicBool,
) -> anyhow::Result<usize> {
    run_one_sub_scrape_impl(req, url, dry_run, hooks, abort, None)
}

fn run_one_sub_scrape_impl(
    req: &ScrapeRequest,
    url: &str,
    dry_run: bool,
    mut hooks: Option<&mut ScrapeHooks>,
    abort: &std::sync::atomic::AtomicBool,
    backend_override: Option<std::path::PathBuf>,
) -> anyhow::Result<usize> {
    // Resolve once from the same registry used by previews and preflight.
    let backend = backend_for_url(url);
    if backend == BackendKind::Threadstractor && !crate::plugins::threads_enabled() {
        anyhow::bail!(
            "{}",
            crate::i18n::tf(
                "scraper_threads_plugin_not_enabled",
                &[("pin", crate::plugins::THREADSTRACTOR_PIN)],
            )
        );
    }
    if backend == BackendKind::Tikstractormf && !crate::plugins::tiktok_enabled() {
        anyhow::bail!(
            "{}",
            crate::i18n::tf(
                "scraper_tiktok_plugin_not_enabled",
                &[("pin", crate::plugins::TIKSTRACTOR_PIN)],
            )
        );
    }
    let binary = match backend {
        BackendKind::Threadstractor => crate::providers::threadstractor::Threadstractor::binary()?,
        BackendKind::Tikstractormf => crate::providers::tikstractormf::Tikstractormf::binary()?,
        BackendKind::GalleryDl => match &backend_override {
            Some(path) => path.clone(),
            None => crate::providers::gallery_dl::GalleryDl::binary()?,
        },
    };
    let binary = binary.to_string_lossy().into_owned();
    let mut sub_req = req.clone();
    sub_req.url = url.to_string();
    apply_sub_url_overrides(&mut sub_req, url);
    if backend == BackendKind::GalleryDl {
        crate::application::scraper::session::resolve_cookie_browser(&mut sub_req);
    }
    let mut args = provider_for_backend(backend).build_args(&sub_req)?;
    // Count posts lost to anti-bot JS challenges (rehydration exhausted).
    if dry_run {
        args.push(std::ffi::OsString::from("--get-urls"));
        let mut run_res: anyhow::Result<()> = Err(anyhow::anyhow!("uninitialized"));
        let mut did_run = false;
        if let Some(hooks) = hooks.as_deref_mut() {
            let on_file = &mut hooks.on_file;
            let on_log = &mut hooks.on_log;
            run_res = crate::process::Executor::run_streaming(
                &binary,
                &args,
                abort,
                &mut |line| on_file(line),
                &mut |line| on_log(line),
            )
            .map(|_| ())
            .map_err(|e| anyhow::anyhow!(e));
            did_run = true;
        }
        if !did_run {
            run_res = crate::process::Executor::run_streaming(
                &binary,
                &args,
                abort,
                &mut |line| println!("{line}"),
                &mut |line| eprintln!("{line}"),
            )
            .map(|_| ())
            .map_err(|e| anyhow::anyhow!(e));
        }
        if run_res.is_ok() {
            return Ok(0);
        }
        if backend == BackendKind::GalleryDl
            && backend_override.is_none()
            && let Err(e) = &run_res
        {
            let msg = e.to_string();
            if is_edge_block(&msg)
                && let Ok(bin_path) = crate::providers::gallery_dl::GalleryDl::binary()
                && let Some(fb) = crate::application::backend::fallback_for(&bin_path)
            {
                if let Some(hooks) = hooks.as_deref_mut() {
                    let hf = &mut hooks.on_log;
                    hf(
                        "[scrapmf] bundled gallery-dl blocked by Cloudflare (403); retrying with system gallery-dl",
                    );
                }
                tracing::warn!(
                    "bundled gallery-dl blocked by Cloudflare; retrying with system gallery-dl"
                );
                let mut sub_req = req.clone();
                sub_req.url = url.to_string();
                apply_sub_url_overrides(&mut sub_req, url);
                crate::application::scraper::session::resolve_cookie_browser(&mut sub_req);
                let mut args2 = provider_for_backend(backend).build_args(&sub_req)?;
                args2.push(std::ffi::OsString::from("--get-urls"));
                let mut retry_res: anyhow::Result<()> = Err(anyhow::anyhow!("uninitialized"));
                let mut retry_ran = false;
                if let Some(hooks) = hooks.as_deref_mut() {
                    let on_file = &mut hooks.on_file;
                    let on_log = &mut hooks.on_log;
                    retry_res = crate::process::Executor::run_streaming(
                        &fb.to_string_lossy(),
                        &args2,
                        abort,
                        &mut |line| on_file(line),
                        &mut |line| on_log(line),
                    )
                    .map(|_| ())
                    .map_err(|e| anyhow::anyhow!(e));
                    retry_ran = true;
                }
                if !retry_ran {
                    retry_res = crate::process::Executor::run_streaming(
                        &fb.to_string_lossy(),
                        &args2,
                        abort,
                        &mut |line| println!("{line}"),
                        &mut |line| eprintln!("{line}"),
                    )
                    .map(|_| ())
                    .map_err(|e| anyhow::anyhow!(e));
                }
                retry_res?;
                return Ok(0);
            }
        }
        run_res?;
        return Ok(0);
    }

    // Count posts lost to anti-bot JS challenges (rehydration exhausted).
    let challenge_failures = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut run_res: anyhow::Result<()> = Err(anyhow::anyhow!("uninitialized"));
    let mut did_run = false;
    if let Some(hooks) = hooks.as_deref_mut() {
        let on_file = &mut hooks.on_file;
        let on_log = &mut hooks.on_log;
        let counter = challenge_failures.clone();
        run_res = crate::process::Executor::run_streaming(
            &binary,
            &args,
            abort,
            &mut |line| on_file(line),
            &mut |line| {
                tracing::debug!(target = "gallery-dl", "{line}");
                if is_challenge_exhausted_line(line) {
                    counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                if !is_cookie_noise(line) {
                    on_log(line);
                }
            },
        )
        .map(|_| ())
        .map_err(|e| anyhow::anyhow!(e));
        did_run = true;
    }
    if !did_run {
        run_res = crate::process::Executor::run_streaming(
            &binary,
            &args,
            abort,
            &mut |line| println!("{line}"),
            &mut |line| eprintln!("{line}"),
        )
        .map(|_| ())
        .map_err(|e| anyhow::anyhow!(e));
    }

    if run_res.is_ok() {
        return Ok(challenge_failures.load(std::sync::atomic::Ordering::Relaxed));
    }

    // Fallback to system gallery-dl on Cloudflare edge block when using bundled
    if backend == BackendKind::GalleryDl
        && backend_override.is_none()
        && let Err(e) = &run_res
    {
        let msg = e.to_string();
        if is_edge_block(&msg)
            && let Ok(bin_path) = crate::providers::gallery_dl::GalleryDl::binary()
            && let Some(fb) = crate::application::backend::fallback_for(&bin_path)
        {
            if let Some(hooks) = hooks.as_deref_mut() {
                let hf = &mut hooks.on_log;
                hf(
                    "[scrapmf] bundled gallery-dl blocked by Cloudflare (403); retrying with system gallery-dl",
                );
            }
            tracing::warn!(
                "bundled gallery-dl blocked by Cloudflare; retrying with system gallery-dl"
            );
            return run_one_sub_scrape_impl(req, url, dry_run, hooks, abort, Some(fb));
        }
    }

    if let Err(e) = run_res {
        let msg = e.to_string();
        // A cached profile can belong to another account or browser profile.
        // Keep the explicit identity on failure and offer manual recovery.
        if (msg.contains("Failed to decrypt cookie (DPAPI)")
            || msg.contains("'NoneType' object has no attribute 'decode'"))
            && req.cookies_from_browser.is_some()
            && req.cookies_file.is_none()
        {
            return Err(anyhow::anyhow!(
                "{msg}\n  help: gallery-dl could not decrypt this browser's cookies on Windows.\n  \
                 create a cookie profile in scrapmf (Configuration -> Cookie profiles),\n  \
                 use Firefox, or export cookies to a Netscape cookies.txt and pass --cookies <file>"
            ));
        }
        return Err(e);
    }
    Ok(challenge_failures.load(std::sync::atomic::Ordering::Relaxed))
}
