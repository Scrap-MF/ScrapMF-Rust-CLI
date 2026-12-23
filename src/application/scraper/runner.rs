use super::ScrapeHooks;
use super::diagnostics::{
    FailureKind, classify_failure, is_challenge_exhausted_line, is_cookie_noise,
};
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
        BackendKind::GalleryDl => crate::providers::gallery_dl::GalleryDl::binary()?,
    };
    // Older plugin releases retry 429 (and TikTok CDN 403) inside their
    // process, before stderr reaches us. Check the actual binary, not the
    // version marker: local installations and managed versions can differ.
    if matches!(
        backend,
        BackendKind::Threadstractor | BackendKind::Tikstractormf
    ) {
        anyhow::ensure!(
            crate::plugins::supports_stop_on_restriction(&binary),
            "{backend:?} does not support --stop-on-restriction; refusing to contact {url} \
             until a safe plugin release is installed"
        );
    }
    let mut sub_req = req.clone();
    sub_req.url = url.to_string();
    apply_sub_url_overrides(&mut sub_req, url);
    if backend == BackendKind::GalleryDl {
        crate::application::scraper::session::resolve_cookie_browser(&mut sub_req);
    }
    let mut args = provider_for_backend(backend).build_args(&sub_req)?;
    if dry_run {
        // This still contacts the site. Apply the same restriction policy.
        args.push(std::ffi::OsString::from("--get-urls"));
    }

    let binary = if backend == BackendKind::GalleryDl {
        crate::providers::gallery_dl::guarded_command(binary, &mut args, req.require_http_guard)?
    } else {
        binary
    };
    let binary = binary.to_string_lossy();
    let mut challenge_failures = 0;
    // Capture restrictions as they arrive: the process may exit 0 or emit more
    // than 40 subsequent stderr lines, hiding the original signal in its tail.
    let mut restriction: Option<(FailureKind, String)> = None;
    let mut retry_after = None;
    let stop = std::sync::atomic::AtomicBool::new(false);
    let (mut on_file, mut on_log) = match hooks {
        Some(hooks) => (Some(&mut hooks.on_file), Some(&mut hooks.on_log)),
        None => (None, None),
    };
    let result = crate::process::Executor::run_streaming_stopping_on(
        &binary,
        &args,
        abort,
        &stop,
        &mut |line| {
            if let Some(callback) = on_file.as_mut() {
                callback(line);
            } else {
                println!("{line}");
            }
        },
        &mut |line| {
            tracing::debug!(target = "gallery-dl", "{line}");
            if !dry_run && is_challenge_exhausted_line(line) {
                challenge_failures += 1;
            }
            let kind = classify_failure(line);
            if let Some(offset) = line.to_ascii_lowercase().find("retry-after:") {
                let raw = line[offset + "retry-after:".len()..].trim();
                if raw.parse::<u64>().is_ok() || httpdate::parse_http_date(raw).is_ok() {
                    retry_after = Some(raw.to_owned());
                }
            }
            if kind.stops_run() {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
                // Prefer an explicit rate limit / checkpoint over a generic 403.
                if restriction
                    .as_ref()
                    .is_none_or(|(old, _)| restriction_priority(kind) > restriction_priority(*old))
                {
                    restriction = Some((kind, line.to_string()));
                }
            }
            if !is_cookie_noise(line) || dry_run {
                if let Some(callback) = on_log.as_mut() {
                    callback(line);
                } else {
                    eprintln!("{line}");
                }
            }
        },
    );
    // A cancellation racing a restriction must not discard the session pause.
    if let Some((_, mut line)) = restriction {
        if let Some(delay) = retry_after
            && !line.to_ascii_lowercase().contains("retry-after:")
        {
            line.push_str(&format!("; Retry-After: {delay}"));
        }
        // Do not retry with another backend: a 403 can be an account decision,
        // not necessarily a TLS/Cloudflare edge block.
        return Err(anyhow::anyhow!("site restriction reported: {line}"));
    }
    result.map_err(anyhow::Error::from)?;
    Ok(challenge_failures)
}

fn restriction_priority(kind: FailureKind) -> u8 {
    match kind {
        FailureKind::AccountRestricted => 4,
        FailureKind::ChallengeRequired => 3,
        FailureKind::RateLimited => 2,
        FailureKind::Unauthorized => 2,
        FailureKind::AccessDenied => 1,
        _ => 0,
    }
}
