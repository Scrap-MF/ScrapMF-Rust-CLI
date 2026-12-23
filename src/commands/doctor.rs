use anyhow::Result;

use crate::config;
use crate::output;
use crate::providers::gallery_dl::GalleryDl;
use crate::providers::{Provider, browser::detect_available_browsers};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Level {
    Success,
    Info,
    Warn,
    Error,
    Help,
}

#[derive(Debug, Clone)]
pub struct CheckLine {
    pub level: Level,
    pub text: String,
}

/// How many days ago a channel's cookie database was last written, if found.
///
/// A profile directory left behind by an uninstalled browser keeps its database
/// on disk, and a database that stopped changing is the clearest sign the
/// session in it is long dead — it looks perfectly valid otherwise.
fn cookie_db_stale_days(ch: &crate::browsers::BrowserChannel) -> Option<u64> {
    let db = crate::browsers::find_cookie_db(ch, "Cookies")?.path;
    let modified = std::fs::metadata(&db).ok()?.modified().ok()?;
    let age = std::time::SystemTime::now().duration_since(modified).ok()?;
    Some(age.as_secs() / 86_400)
}

fn check_site_configs(ok: &mut bool) -> Vec<CheckLine> {
    let Some(dir) = config::sites_dir() else {
        return Vec::new();
    };
    site_configs_in(&dir, ok)
}

fn site_configs_in(dir: &std::path::Path, ok: &mut bool) -> Vec<CheckLine> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut files: Vec<std::path::PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    files.sort();

    let mut broken = 0usize;
    for path in &files {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        match std::fs::read_to_string(path) {
            Err(e) => {
                out.push(CheckLine {
                    level: Level::Error,
                    text: crate::i18n::tf(
                        "doctor_site_cannot_read",
                        &[("name", &name), ("e", &e.to_string())],
                    ),
                });
                *ok = false;
                broken += 1;
            }
            Ok(raw) => match toml::from_str::<config::Site>(&raw) {
                Err(e) => {
                    out.push(CheckLine {
                        level: Level::Error,
                        text: crate::i18n::tf(
                            "doctor_site_does_not_parse",
                            &[("name", &name), ("e", &config::layer_parse_error(&e, &raw))],
                        ),
                    });
                    out.push(CheckLine {
                        level: Level::Help,
                        text: crate::i18n::t("doctor_site_fix_or_delete"),
                    });
                    *ok = false;
                    broken += 1;
                }
                Ok(site)
                    if site.site.is_none()
                        && site.pattern.is_none()
                        && site.extractor.is_empty() =>
                {
                    out.push(CheckLine {
                        level: Level::Error,
                        text: crate::i18n::tf("doctor_site_empty_identity", &[("name", &name)]),
                    });
                    out.push(CheckLine {
                        level: Level::Help,
                        text: crate::i18n::t("doctor_site_delete_to_regenerate"),
                    });
                    *ok = false;
                    broken += 1;
                }
                Ok(_) => {}
            },
        }
    }

    if files.is_empty() {
        out.push(CheckLine {
            level: Level::Warn,
            text: crate::i18n::tf(
                "doctor_no_site_configs",
                &[("dir", &dir.display().to_string())],
            ),
        });
    } else if broken == 0 {
        out.push(CheckLine {
            level: Level::Success,
            text: crate::i18n::tf("doctor_site_configs_ok", &[("n", &files.len().to_string())]),
        });
    }
    out
}

/// Collect all checks as structured lines (used by both CLI and TUI).
pub fn collect(verbose: u8) -> (Vec<CheckLine>, bool) {
    let mut out: Vec<CheckLine> = Vec::new();
    let mut ok = true;
    match config::load() {
        Ok(config) => {
            for diagnostic in &config.diagnostics {
                out.push(CheckLine {
                    level: Level::Error,
                    text: diagnostic.to_string(),
                });
                ok = false;
            }
        }
        Err(error) => {
            out.push(CheckLine {
                level: Level::Error,
                text: format!("cannot load configuration: {error}"),
            });
            ok = false;
        }
    }
    for diagnostic in config::load_tasks_with_diagnostics().diagnostics {
        out.push(CheckLine {
            level: Level::Error,
            text: diagnostic.to_string(),
        });
        ok = false;
    }

    // Check gallery-dl (resolved source: bundled pinned > overrides > system)
    let gallery = GalleryDl;
    let source = crate::application::backend::resolve(
        config::load()
            .unwrap_or_default()
            .backend
            .gallery_dl_path
            .clone(),
    );
    if gallery.is_available() {
        match gallery.version() {
            Ok(v) if !v.is_empty() => {
                // Upgrading scrapmf does not reinstall the backend — only
                // `scrapmf setup` does — so the two drift apart silently. The
                // old line printed "pinned v1.32.17" next to an installed 1.32.16
                // without noticing they disagreed, which is exactly the state
                // that reproduced a fixed upstream bug and read as a scrapmf bug.
                let managed = matches!(source, crate::application::backend::Source::Managed(_));
                let drifted = managed && v != crate::application::backend::gallery_dl_pin();
                out.push(CheckLine {
                    level: if drifted { Level::Warn } else { Level::Success },
                    text: if drifted {
                        crate::i18n::tf(
                            "doctor_gallery_dl_drifted",
                            &[
                                ("v", &v),
                                ("label", source.label()),
                                ("pin", &crate::application::backend::gallery_dl_pin()),
                            ],
                        )
                    } else {
                        {
                            let pinned = if managed {
                                crate::i18n::tf(
                                    "doctor_gallery_dl_pinned",
                                    &[("pin", &crate::application::backend::gallery_dl_pin())],
                                )
                            } else {
                                String::new()
                            };
                            crate::i18n::tf(
                                "doctor_gallery_dl_found",
                                &[("v", &v), ("label", source.label()), ("pinned", &pinned)],
                            )
                        }
                    },
                });
            }
            Ok(_) | Err(_) => {
                out.push(CheckLine {
                    level: Level::Error,
                    text: crate::i18n::t("doctor_gallery_dl_version_failed"),
                });
                ok = false;
            }
        }
    } else {
        out.push(CheckLine {
            level: Level::Error,
            text: crate::i18n::t("gallery_dl_not_found"),
        });
        out.push(CheckLine {
            level: Level::Help,
            text: crate::i18n::t("gallery_dl_setup_help"),
        });
        ok = false;
    }

    // Check yt-dlp (managed/pinned only)
    match crate::application::backend::yt_dlp_executable() {
        Ok(p) => out.push(CheckLine {
            level: Level::Success,
            text: crate::i18n::tf("doctor_ytdlp_found", &[("path", &p.display().to_string())]),
        }),
        Err(_) => {
            out.push(CheckLine {
                level: Level::Warn,
                text: crate::i18n::t("doctor_ytdlp_not_installed"),
            });
        }
    }

    // Check threadstractormf via the plugins system
    {
        use crate::plugins::PluginState;
        match crate::plugins::threads_state() {
            PluginState::Enabled(v) => {
                out.push(CheckLine {
                    level: Level::Success,
                    text: crate::i18n::tf("doctor_plugins_threads_enabled", &[("v", &v)]),
                });
                if !crate::plugins::resolve_binary()
                    .is_ok_and(|path| crate::plugins::supports_stop_on_restriction(&path))
                {
                    out.push(CheckLine {
                        level: Level::Warn,
                        text: "Threads plugin cannot be used for scraping until it supports \
                               --stop-on-restriction"
                            .into(),
                    });
                }
            }
            PluginState::Disabled => out.push(CheckLine {
                level: Level::Info,
                text: crate::i18n::t("doctor_plugins_threads_disabled"),
            }),
            PluginState::NotInstalled => out.push(CheckLine {
                level: Level::Info,
                text: crate::i18n::t("doctor_plugins_threads_not_installed"),
            }),
        }
        match crate::plugins::tiktok_state() {
            PluginState::Enabled(v) => {
                out.push(CheckLine {
                    level: Level::Success,
                    text: crate::i18n::tf("doctor_plugins_tiktok_enabled", &[("v", &v)]),
                });
                if !crate::plugins::resolve_tiktok_binary()
                    .is_ok_and(|path| crate::plugins::supports_stop_on_restriction(&path))
                {
                    out.push(CheckLine {
                        level: Level::Warn,
                        text: "TikTok plugin cannot be used for scraping until it supports \
                               --stop-on-restriction"
                            .into(),
                    });
                }
            }
            PluginState::Disabled => out.push(CheckLine {
                level: Level::Info,
                text: crate::i18n::t("doctor_plugins_tiktok_disabled"),
            }),
            PluginState::NotInstalled => out.push(CheckLine {
                level: Level::Info,
                text: crate::i18n::t("doctor_plugins_tiktok_not_installed"),
            }),
        }
        match crate::plugins::termux_scan_state() {
            PluginState::Enabled(_) => {
                out.push(CheckLine {
                    level: Level::Success,
                    text: crate::i18n::t("doctor_plugins_termux_enabled"),
                });
                // A scan aimed at app-private storage exits 0 and indexes
                // nothing, so "enabled" alone would read as working.
                let out_dir = crate::config::load()
                    .map(|c| crate::config::expand_output_dir(&c.general.output_dir))
                    .unwrap_or_default();
                if !out_dir.as_os_str().is_empty() {
                    match crate::application::media_scan::resolve_target(&out_dir) {
                        crate::application::media_scan::ScanTarget::PrivateStorage(p) => {
                            let name = p
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| "scrapmf".to_string());
                            out.push(CheckLine {
                                level: Level::Warn,
                                text: crate::i18n::tf(
                                    "doctor_termux_private_storage",
                                    &[("path", &p.display().to_string()), ("name", &name)],
                                ),
                            });
                        }
                        crate::application::media_scan::ScanTarget::Missing(_) => {
                            out.push(CheckLine {
                                level: Level::Warn,
                                text: crate::i18n::tf(
                                    "doctor_termux_missing_dir",
                                    &[("dir", &out_dir.display().to_string())],
                                ),
                            })
                        }
                        crate::application::media_scan::ScanTarget::Ready(p) => {
                            out.push(CheckLine {
                                level: Level::Info,
                                text: crate::i18n::tf(
                                    "doctor_termux_target",
                                    &[("path", &p.display().to_string())],
                                ),
                            })
                        }
                    }
                }
            }
            PluginState::Disabled => out.push(CheckLine {
                level: Level::Info,
                text: crate::i18n::t("doctor_plugins_termux_disabled"),
            }),
            PluginState::NotInstalled => out.push(CheckLine {
                level: Level::Info,
                text: crate::i18n::t("doctor_plugins_termux_not_installed"),
            }),
        }
    }

    // Check browsers for cookies
    let browsers = detect_available_browsers();
    let available: Vec<_> = browsers.iter().filter(|b| b.available).collect();
    if available.is_empty() {
        out.push(CheckLine {
            level: Level::Info,
            text: crate::i18n::t("no_cookie_dbs").replace(
                "{list}",
                &crate::browsers::CHANNELS
                    .iter()
                    .map(|c| c.id)
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        });
        for b in &browsers {
            tracing::debug!(browser = %b.id, display = %b.display, "browser check");
        }
    } else {
        out.push(CheckLine {
            level: Level::Success,
            text: crate::i18n::t("doctor_browsers_with_cookies"),
        });
        for b in available {
            out.push(CheckLine {
                level: Level::Info,
                text: crate::i18n::tf("doctor_browser_item", &[("display", &b.display)]),
            });
        }
    }

    // Keyring diagnostics (Unix only).
    if cfg!(unix) {
        let has_secret_tool = which::which("secret-tool").is_ok();
        // `kwallet-query` is the legacy KDE 4 client; a modern Plasma 6 install
        // ships `kwalletctl6` and no legacy binary at all.
        let kwallet_clients: Vec<&str> = crate::browsers::kwallet_clients()
            .iter()
            .copied()
            .filter(|b| which::which(b).is_ok())
            .collect();
        out.push(CheckLine {
            level: if has_secret_tool {
                Level::Success
            } else {
                Level::Info
            },
            text: if has_secret_tool {
                crate::i18n::t("doctor_secret_tool_found")
            } else {
                crate::i18n::t("doctor_secret_tool_not_found")
            },
        });
        out.push(CheckLine {
            level: if kwallet_clients.is_empty() {
                Level::Info
            } else {
                Level::Success
            },
            text: if kwallet_clients.is_empty() {
                crate::i18n::t("doctor_kwallet_none")
            } else {
                crate::i18n::tf(
                    "doctor_kwallet_found",
                    &[("clients", &kwallet_clients.join(", "))],
                )
            },
        });
        // A v11 cookie DB cannot be decrypted without a D-Bus session. Report
        // the socket that was actually located rather than merely whether
        // DBUS_SESSION_BUS_ADDRESS is set: libdbus discovers the bus on its
        // own, so an unset variable does not mean a broken keyring.
        let bus = crate::config::cookies::resolve_dbus_address_for_doctor();
        out.push(CheckLine {
            level: if bus.is_some() {
                Level::Success
            } else {
                Level::Warn
            },
            text: match &bus {
                Some(addr) => {
                    crate::i18n::tf("doctor_dbus_reachable", &[("addr", &addr.to_string())])
                }
                None if crate::config::cookies::keyring_outside_namespace_for_doctor() => {
                    crate::i18n::t("doctor_dbus_outside_namespace")
                }
                None => crate::i18n::t("doctor_dbus_none"),
            },
        });
    } else {
        // Windows: report DPAPI / Local State availability per detected browser.
        out.push(CheckLine {
            level: Level::Info,
            text: "Windows cookie capture uses DPAPI (current user) + AES-256-GCM".to_string(),
        });
        for ch in crate::browsers::CHANNELS {
            if let Some(db) = crate::browsers::find_cookie_db(ch, "Cookies") {
                let ls = db.path.ancestors().find_map(|a| {
                    if a.file_name().and_then(|n| n.to_str()) == Some("User Data") {
                        Some(a.join("Local State"))
                    } else {
                        None
                    }
                });
                let state = match ls {
                    Some(p) if p.is_file() => {
                        if let Ok(content) = std::fs::read_to_string(&p) {
                            if let Ok(json) = serde_json::from_str::<serde_json::Value>(&content) {
                                if json
                                    .get("os_crypt")
                                    .and_then(|o| o.get("encrypted_key"))
                                    .and_then(serde_json::Value::as_str)
                                    .is_some()
                                {
                                    "Local State OK"
                                } else {
                                    "no os_crypt.encrypted_key"
                                }
                            } else {
                                "invalid Local State JSON"
                            }
                        } else {
                            "cannot read Local State"
                        }
                    }
                    _ => "Local State not found",
                };
                out.push(CheckLine {
                    level: if state == "Local State OK" {
                        Level::Success
                    } else {
                        Level::Warn
                    },
                    text: format!("{}: {}", ch.display, state),
                });
            }
        }
    }

    // Check resolved backend binary is reachable
    if crate::application::backend::gallery_dl_executable().is_ok() {
        tracing::debug!("backend resolution OK");
        if verbose > 0 {
            out.push(CheckLine {
                level: Level::Success,
                text: crate::i18n::t("doctor_backend_resolution_ok"),
            });
        }
    }

    // Download archive stats (per-account JSONL files)
    if let Some(archive_dir) =
        crate::config::config_path().and_then(|p| p.parent().map(|b| b.join("archive")))
    {
        let mut files = 0usize;
        let mut entries = 0usize;
        if let Ok(rd) = std::fs::read_dir(&archive_dir) {
            for site in rd.flatten() {
                let site_path = site.path();
                if !site_path.is_dir() {
                    continue;
                }
                if let Ok(accounts) = std::fs::read_dir(site_path) {
                    for acc in accounts.flatten() {
                        if acc.path().extension().is_some_and(|e| e == "jsonl")
                            && let Ok(content) = std::fs::read_to_string(acc.path())
                        {
                            files += 1;
                            entries += content.lines().filter(|l| !l.trim().is_empty()).count();
                        }
                    }
                }
            }
        }
        if files == 0 {
            out.push(CheckLine {
                level: Level::Info,
                text: crate::i18n::t("download_archive_empty").to_string(),
            });
        } else {
            out.push(CheckLine {
                level: Level::Success,
                text: crate::i18n::tf(
                    "doctor_download_archive",
                    &[
                        ("entries", &entries.to_string()),
                        ("files", &files.to_string()),
                        ("dir", &archive_dir.display().to_string()),
                    ],
                ),
            });
        }
    }

    // Check temp dir writable
    let test_dir = std::env::temp_dir().join("scrapmf_doctor_test");
    match std::fs::create_dir_all(&test_dir) {
        Ok(()) => {
            let _ = std::fs::remove_dir(&test_dir);
            out.push(CheckLine {
                level: Level::Success,
                text: crate::i18n::tf(
                    "doctor_temp_dir_writable",
                    &[("dir", &test_dir.display().to_string())],
                ),
            });
        }
        Err(e) => {
            out.push(CheckLine {
                level: Level::Error,
                text: crate::i18n::tf("doctor_temp_dir_not_writable", &[("e", &e.to_string())]),
            });
            ok = false;
        }
    }

    // What session every site will actually use. This was invisible until now:
    // the browser lived in each sites/*.toml, and on a machine with two installs
    // of the same browser the one being read could be an abandoned profile.
    let cfg_for_session = crate::config::load().unwrap_or_default();
    match cfg_for_session.general.cookies_from_browser.as_deref() {
        None => out.push(CheckLine {
            level: Level::Warn,
            text: crate::i18n::t("doctor_browser_cookies_not_set"),
        }),
        Some(id) => {
            let ch = crate::browsers::resolve_channel(id);
            let found = ch
                .map(|c| {
                    crate::providers::browser::detect_available_browsers()
                        .into_iter()
                        .find(|b| b.id == c.id)
                        .is_some_and(|b| b.available)
                })
                .unwrap_or(false);
            let label = ch
                .map(|c| c.display.to_string())
                .unwrap_or_else(|| id.to_string());
            if ch.is_none() {
                out.push(CheckLine {
                    level: Level::Error,
                    text: crate::i18n::tf("doctor_browser_cookies_unknown", &[("id", id)]),
                });
                ok = false;
            } else if found {
                // Name the account: for private content it decides everything,
                // and two browsers on the same machine can be two different
                // accounts. Also warn when the cookie database has gone quiet,
                // which is what an abandoned profile directory looks like.
                let text = crate::i18n::tf(
                    "doctor_browser_cookies_used",
                    &[("label", &label), ("id", id)],
                );
                // Instagram account hint intentionally omitted from doctor output:
                // it leaked the session's account id into screenshots/logs and
                // is only useful inside a failing scrape's hint, not here.
                let stale = ch.and_then(cookie_db_stale_days).is_some_and(|d| d >= 14);
                let line = CheckLine {
                    level: Level::Success,
                    text,
                };
                out.push(line);
                if stale {
                    out.push(CheckLine {
                        level: Level::Warn,
                        text: crate::i18n::tf("doctor_cookie_db_stale", &[("label", &label)]),
                    });
                }
                // Note: the browser's cookie database is written far more often
                // than the captured session (every page load touches it), so
                // comparing mtimes flagged almost every healthy session as stale
                // and produced a permanent, unactionable warning. The capture is
                // still refreshed automatically on the next scrape when needed.
            } else {
                let (bin_found, db_found) = if let Some(c) = ch {
                    let bin = crate::browsers::binary_for(c).is_some();
                    let db_name = if c.id == "firefox" {
                        "cookies.sqlite"
                    } else {
                        "Cookies"
                    };
                    let db = crate::browsers::find_cookie_db(c, db_name).is_some();
                    (bin, db)
                } else {
                    (false, false)
                };
                let key = if !bin_found && !db_found {
                    "doctor_browser_cookies_unusable"
                } else if !bin_found {
                    "doctor_browser_cookies_no_binary"
                } else {
                    "doctor_browser_cookies_no_db"
                };
                out.push(CheckLine {
                    level: Level::Error,
                    text: crate::i18n::tf(key, &[("label", &label), ("id", id)]),
                });
                ok = false;
            }
        }
    }

    out.extend(check_site_configs(&mut ok));

    if ok {
        out.push(CheckLine {
            level: Level::Success,
            text: crate::i18n::t("all_checks_passed"),
        });
    }
    (out, ok)
}

pub fn run(verbose: u8, json: bool) -> Result<()> {
    tracing::debug!(verbose = verbose, "doctor start");
    if !json {
        println!("{}", crate::i18n::t("doctor_title"));
        println!("─────────────────────────────────────────────");
    }

    let (lines, ok) = collect(verbose);
    if json {
        let arr: Vec<serde_json::Value> = lines
            .iter()
            .map(|l| {
                serde_json::json!({
                    "level": format!("{:?}", l.level),
                    "text": l.text,
                })
            })
            .collect();
        let obj = serde_json::json!({
            "schema_version": 1,
            "status": if ok { "success" } else { "failed" },
            "exit_code": if ok { 0 } else { 1 },
            "ok": ok,
            "lines": arr,
        });
        println!("{}", serde_json::to_string(&obj).unwrap_or_default());
    } else {
        for line in &lines {
            match line.level {
                Level::Success => output::print_success(&line.text),
                Level::Info => output::print_info(&line.text),
                Level::Warn => output::print_warn(&line.text),
                Level::Error => output::print_error(&line.text),
                Level::Help => output::print_help(&line.text),
            }
        }

        println!("─────────────────────────────────────────────");
    }
    if ok {
        // "All checks passed" is already the last line from collect
        Ok(())
    } else {
        Err(anyhow::anyhow!(crate::i18n::t("doctor_checks_failed")))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod site_config_tests {
    use super::{Level, site_configs_in};

    fn seed(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::TempDir::new().expect("tempdir");
        for (name, body) in files {
            std::fs::write(dir.path().join(name), body).expect("seed");
        }
        dir
    }

    fn texts(lines: &[super::CheckLine]) -> String {
        lines
            .iter()
            .map(|l| format!("{:?}: {}", l.level, l.text))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn healthy_site_configs_pass() {
        let dir = seed(&[
            ("instagram.toml", "site = \"instagram\"\n"),
            (
                "vsco.toml",
                "site = \"vsco\"\nextractor = { \"vsco:gallery\" = {} }\n",
            ),
        ]);
        let mut ok = true;
        let lines = site_configs_in(dir.path(), &mut ok);

        assert!(ok, "healthy configs must not fail:\n{}", texts(&lines));
        assert_eq!(
            lines.iter().filter(|l| l.level == Level::Success).count(),
            1,
            "expected one summary line:\n{}",
            texts(&lines)
        );
    }

    /// The whole reason this check exists: a file the user broke by hand used
    /// to be invisible. This is the exact shape that used to destroy a config
    /// — `[rate_limit] sleep = 3` where the field is a String.
    #[test]
    fn unparseable_site_config_is_reported_and_fails() {
        let dir = seed(&[(
            "instagram.toml",
            "site = \"instagram\"\n\n[rate_limit]\nsleep = 3\n\n[extractor]\n",
        )]);
        let mut ok = true;
        let lines = site_configs_in(dir.path(), &mut ok);

        assert!(!ok, "a broken site config must fail the check");
        let out = texts(&lines);
        let marker = crate::i18n::t("doctor_site_does_not_parse")
            .split('—')
            .nth(1)
            .unwrap_or("")
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        assert!(
            out.contains("instagram.toml") && out.contains(&marker),
            "must name the file and the problem:\n{out}"
        );
    }

    #[test]
    fn identity_less_site_config_is_reported() {
        // Parses cleanly, but site/pattern/extractor are all absent — the
        // shape a truncated or hand-stubbed file ends up in.
        let dir = seed(&[("instagram.toml", "extra_args = []\n")]);
        let mut ok = true;
        let lines = site_configs_in(dir.path(), &mut ok);

        assert!(!ok, "identity-less config must fail the check");
        let marker = crate::i18n::t("doctor_site_empty_identity")
            .split('—')
            .nth(1)
            .unwrap_or("")
            .split('(')
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        assert!(
            texts(&lines).contains(&marker),
            "unexpected output:\n{}",
            texts(&lines)
        );
    }

    #[test]
    fn empty_dir_warns_without_failing() {
        let dir = seed(&[]);
        let mut ok = true;
        let lines = site_configs_in(dir.path(), &mut ok);

        assert!(ok, "no site configs is not a failure");
        let marker = crate::i18n::t("doctor_no_site_configs")
            .split("{dir}")
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        assert!(
            texts(&lines).contains(&marker),
            "unexpected output:\n{}",
            texts(&lines)
        );
    }

    /// One broken file among healthy ones: both must be visible, and the
    /// summary must not claim everything is fine.
    #[test]
    fn one_broken_file_does_not_hide_the_healthy_ones() {
        let dir = seed(&[
            ("instagram.toml", "site = \"instagram\"\n"),
            ("tiktok.toml", "site = 42\n"),
        ]);
        let mut ok = true;
        let lines = site_configs_in(dir.path(), &mut ok);

        assert!(!ok);
        let out = texts(&lines);
        assert!(out.contains("tiktok.toml"), "broken file must be named");
        assert!(
            !out.contains("Site configs:"),
            "must not claim success while a file is broken:\n{out}"
        );
    }
}
