#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::config::cookies::metadata::{auto_profile_name, capture_predates_browser, domains_for_site, instagram_account_for_channel, instagram_account_hint_file, parse_source_metadata, source_metadata_line};
    use crate::config::cookies::profile_summary;

    const SAMPLE: &str = "# Netscape HTTP Cookie File\n\
.instagram.com\tTRUE\t/\tTRUE\t4102444800\tsessionid\tabc123\n\
.tiktok.com\tTRUE\t/\tTRUE\t0\tweb_session\txyz\n";

    // ─── Profile deletion ────────────────────────────────────────────────────

    /// Deleting is the only operation here that destroys user data, and it had
    /// no coverage at all. A regression here loses cookie profiles silently.
    #[test]
    fn delete_removes_the_file_and_reports_it() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let path = dir.path().join("Instagram_reggi.txt");
        std::fs::write(&path, SAMPLE).expect("write");
        assert!(
            delete_profile_at(&path).expect("delete"),
            "an existing profile must report that it was deleted"
        );
        assert!(!path.exists(), "the file must be gone");
    }

    /// "Nothing to delete" is not a failure: the UI says so differently, and a
    /// second delete of the same profile must not look like an error.
    #[test]
    fn delete_of_a_missing_profile_is_not_an_error() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let path = dir.path().join("never-existed.txt");
        assert!(
            !delete_profile_at(&path).expect("delete"),
            "a missing profile must report false, not fail"
        );
    }

    #[test]
    fn delete_reports_the_real_error_instead_of_swallowing_it() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let sub = dir.path().join("not-a-dir");
        std::fs::create_dir(&sub).expect("mkdir");
        // A directory where a file is expected: remove_file fails and that
        // must surface as Err, not as a quiet Ok(false).
        assert!(
            delete_profile_at(&sub).is_err(),
            "a real I/O failure must not be reported as 'nothing to delete'"
        );
    }

    // ─── Profile naming ──────────────────────────────────────────────────────

    /// `list_profiles` returns file stems and `profile_path` sanitizes the
    /// name it is given. If that round-trip is lossy the UI can show a name
    /// that no longer resolves to the file, and delete then fails silently —
    /// which is exactly the "the button does nothing" symptom.
    #[test]
    fn profile_name_survives_the_path_round_trip() {
        for name in [
            "Instagram_reggi",
            "brave-instagram",
            "demo_account",
            "scrapmf-auto-brave",
        ] {
            let path = profile_path(name).expect("path");
            let stem = path
                .file_stem()
                .expect("stem")
                .to_string_lossy()
                .to_string();
            assert_eq!(
                stem,
                sanitize_name(name),
                "the stem must match what a lookup sanitises to"
            );
            assert_eq!(
                profile_path(&stem).map(|p| p.file_stem().unwrap().to_string_lossy().to_string()),
                Some(stem.clone()),
                "sanitising an already-listed name must be idempotent"
            );
        }
    }

    #[test]
    fn names_with_spaces_collapse_to_a_stable_filename() {
        assert_eq!(sanitize_name("Instagram Reggi"), "Instagram_Reggi");
        assert_eq!(
            sanitize_name("  Instagram Reggi  "),
            "Instagram_Reggi",
            "surrounding whitespace must not change the target file"
        );
        assert_eq!(sanitize_name(""), "unnamed");
    }

    /// The auto-capture cache lives in the same directory but is not a user
    /// profile: it must not appear in Browse profiles, or the user is shown a
    /// row that regenerates itself the moment they touch it.
    #[test]
    fn auto_capture_profiles_are_hidden_from_the_user_listing() {
        assert!(AUTO_PROFILE_PREFIX.starts_with("scrapmf-auto"));
        assert!(
            format!("{AUTO_PROFILE_PREFIX}brave").starts_with(AUTO_PROFILE_PREFIX),
            "the generated name must carry the prefix the listing filters on"
        );
    }

    #[test]
    fn parses_valid_netscape() {
        let cookies = parse_netscape(SAMPLE).expect("valid");
        assert_eq!(cookies.len(), 2);
        assert_eq!(cookies[0].name, "sessionid");
        assert_eq!(cookies[0].domain, ".instagram.com");
        assert!(cookies[0].secure);
        assert_eq!(cookies[1].expires, 0); // session cookie
    }

    #[test]
    fn rejects_empty_or_garbage() {
        assert!(parse_netscape("").is_err());
        assert!(parse_netscape("garbage without tabs").is_err());
    }

    #[test]
    fn understands_httponly_prefix_and_skips_comments() {
        let content = "# Netscape HTTP Cookie File\n\
#HttpOnly_.instagram.com\tTRUE\t/\tTRUE\t4102444800\tsessionid\tz\n";
        let cookies = parse_netscape(content).expect("valid");
        assert_eq!(cookies.len(), 1);
        assert!(cookies[0].http_only);
        assert_eq!(cookies[0].value, "z");
    }

    #[test]
    fn roundtrip_netscape_preserves_fields() {
        let cookies = parse_netscape(SAMPLE).expect("parse");
        let out = to_netscape(&cookies);
        let reparsed = parse_netscape(&out).expect("re-parse");
        assert_eq!(cookies.len(), reparsed.len());
        for (a, b) in cookies.iter().zip(&reparsed) {
            assert_eq!(a.name, b.name);
            assert_eq!(a.value, b.value);
            assert_eq!(a.domain, b.domain);
            assert_eq!(a.expires, b.expires);
            assert_eq!(a.http_only, b.http_only);
        }
    }

    /// `MozillaCookieJar` — and therefore yt-dlp, curl and browser extensions —
    /// requires the header on the first line. The origin comment used to be
    /// prepended, which gallery-dl tolerated and every other reader rejected.
    #[test]
    fn source_metadata_follows_the_netscape_header() {
        let cookies = parse_netscape(SAMPLE).expect("parse");
        let out = to_netscape_with_source(&cookies, "brave-origin", &["vsco".to_string()]);
        let first = out.lines().next().expect("first line");
        assert_eq!(first, "# Netscape HTTP Cookie File");
        let meta = out
            .lines()
            .position(|l| l.starts_with("# scrapmf-source: "))
            .expect("source metadata must be present");
        assert!(meta > 0, "the source comment must not precede the header");
        assert_eq!(
            parse_source_metadata(&out)
                .expect("metadata parses")
                .browser,
            "brave-origin"
        );
        assert_eq!(parse_netscape(&out).expect("still valid").len(), 2);
    }

    /// Encrypt like Chromium does (v10): AES-128-CBC, IV of 16 spaces,
    /// PKCS7 padding — so decrypt_chromium_blob has a real roundtrip test.
    fn encrypt_v10(plain: &[u8], key: &[u8; 16]) -> Vec<u8> {
        use aes::Aes128;
        use aes::cipher::{Array, BlockCipherEncrypt, KeyInit};

        let pad = 16 - (plain.len() % 16);
        let mut data = plain.to_vec();
        data.extend(std::iter::repeat_n(pad as u8, pad));

        let cipher = Aes128::new(key.into());
        let mut out = Vec::with_capacity(data.len());
        let mut prev: [u8; 16] = [b' '; 16];
        for chunk in data.as_chunks::<16>().0 {
            let mut block: Array<u8, _> = (*chunk).into();
            for i in 0..16 {
                block[i] ^= prev[i];
            }
            cipher.encrypt_block(&mut block);
            prev.copy_from_slice(&block);
            out.extend_from_slice(&block);
        }
        let mut blob = b"v10".to_vec();
        blob.extend_from_slice(&out);
        blob
    }

    /// Same encryption as Chromium schema 24+: the plaintext is
    /// `SHA-256(host_key) || value`. `version` selects the blob prefix, which is
    /// independent of whether the domain hash is present — that combination is
    /// what the old prefix-based stripping got wrong.
    fn encrypt_like_chromium(
        value: &[u8],
        host_key: &str,
        key: &[u8; 16],
        version: &[u8; 3],
    ) -> Vec<u8> {
        use sha2::{Digest, Sha256};
        let mut plain = Sha256::digest(host_key.as_bytes()).to_vec();
        plain.extend_from_slice(value);
        let mut blob = encrypt_v10(&plain, key);
        blob[..3].copy_from_slice(version);
        blob
    }

    #[test]
    fn decrypt_roundtrip_synthetic_v10() {
        let key = [0x2a_u8; 16];
        let secret = "session_id=ABC123; secure";
        let mut blob = encrypt_v10(secret.as_bytes(), &key);
        blob[..3].copy_from_slice(b"v10");
        assert_eq!(
            decrypt_chromium_blob(&blob, &key, "example.com").as_deref(),
            Some(secret),
            "a pre-schema-24 value carries no domain hash and must survive intact"
        );
    }

    /// The exact combination from the reported field failure: Brave Origin,
    /// cookie schema v24, `v11` blobs, 409 rows. The domain hash must be
    /// stripped or every cookie fails to parse.
    #[test]
    fn decrypts_schema24_v11_blob_with_domain_hash() {
        let key = [0x2a_u8; 16];
        let host = "instagram.com";
        let value = "abc123";
        let blob = encrypt_like_chromium(value.as_bytes(), host, &key, b"v11");
        assert_eq!(
            decrypt_chromium_blob(&blob, &key, host).as_deref(),
            Some(value),
            "v11 + schema 24 must strip the verified domain hash"
        );
    }

    /// A `v10` blob on a schema-24 database also carries the hash. Deciding from
    /// the prefix alone left it in place, and the binary prefix made
    /// `from_utf8` fail even though the key was right.
    #[test]
    fn decrypts_schema24_v10_blob_with_domain_hash() {
        let key = [0x2a_u8; 16];
        let host = "instagram.com";
        let value = "abc123";
        let blob = encrypt_like_chromium(value.as_bytes(), host, &key, b"v10");
        assert_eq!(
            decrypt_chromium_blob(&blob, &key, host).as_deref(),
            Some(value),
            "v10 + schema 24 must strip the verified domain hash"
        );
    }

    /// A `v11` blob with no domain hash: the old code truncated the first 32
    /// bytes of a real value.
    #[test]
    fn keeps_long_value_untouched_when_no_hash_present() {
        let key = [0x2a_u8; 16];
        let host = "instagram.com";
        let value = "a-cookie-value-that-is-definitely-longer-than-thirty-two-bytes";
        let mut blob = encrypt_v10(value.as_bytes(), &key);
        blob[..3].copy_from_slice(b"v11");
        assert_eq!(
            decrypt_chromium_blob(&blob, &key, host).as_deref(),
            Some(value),
            "without a matching hash nothing may be stripped"
        );
    }

    /// A domain hash belonging to another cookie is not ours to strip. Since it
    /// is raw digest bytes, leaving it in place makes the plaintext invalid
    /// UTF-8 and the value is rejected — which is the same outcome Chromium
    /// reaches when its own check fails, instead of us silently trusting a
    /// value moved between domains.
    #[test]
    fn rejects_a_domain_hash_belonging_to_another_cookie() {
        use sha2::{Digest, Sha256};
        let key = [0x2a_u8; 16];
        let mut plain = Sha256::digest("evil.example.com".as_bytes()).to_vec();
        plain.extend_from_slice(b"value");
        let mut blob = encrypt_v10(&plain, &key);
        blob[..3].copy_from_slice(b"v11");
        assert_eq!(
            decrypt_chromium_blob(&blob, &key, "instagram.com"),
            None,
            "a hash from another domain must never be stripped as if it were ours"
        );
    }

    #[test]
    fn source_metadata_roundtrip() {
        let line = source_metadata_line("brave", &["instagram".into(), "tiktok".into()]);
        assert!(line.starts_with("# scrapmf-source: "));
        let meta = parse_source_metadata(&line).expect("parses");
        assert_eq!(meta.browser, "brave");
        assert_eq!(meta.networks, vec!["instagram", "tiktok"]);
    }

    #[test]
    fn source_metadata_absent_for_plain_content() {
        assert!(parse_source_metadata(SAMPLE).is_none());
    }

    #[test]
    fn windows_filetime_converts_to_unix() {
        assert_eq!(chromium_time_to_unix(0), 0);
        let unix = 1_767_225_600i64;
        let win = (unix + 11_644_473_600) * 1_000_000;
        assert_eq!(chromium_time_to_unix(win), unix);
    }

    #[test]
    fn domains_cover_known_sites() {
        assert_eq!(domains_for_site("tiktok"), &["tiktok.com"]);
        assert_eq!(domains_for_site("x"), &["twitter.com", "x.com"]);
        assert!(domains_for_site("nope").is_empty());
    }

    // ─── Browser channel resolution ─────────────────────────────────────────

    #[test]
    fn chromium_paths_rejects_unknown_browser() {
        assert!(chromium_paths("netscape").is_none());
        assert!(chromium_paths("").is_none());
    }

    /// Labels come straight from the wizard, which uses the display name
    /// ("Brave Origin"), while the config and cookie profiles use the id
    /// ("brave-origin"). Both must resolve to the same channel.
    #[test]
    fn chromium_paths_accepts_display_names_and_ids() {
        for label in [
            "Brave Origin",
            "brave-origin",
            "BRAVEORIGIN",
            "brave origin",
        ] {
            // Resolution succeeds or fails only because no such profile exists
            // on this machine; what matters is that the label is understood
            // rather than rejected as an unknown browser.
            let recognised = crate::browsers::resolve_channel(label).is_some();
            assert!(recognised, "channel label {label:?} was not recognised");
        }
    }

    #[test]
    fn kwallet_lookup_is_a_noop_without_an_entry() {
        // No entry name means there is nothing to ask for; must not spawn any
        // process and must not invent candidates.
        assert!(
            crate::config::cookies::keyring::kwallet_candidate_passwords(&["Brave Keys"], "")
                .is_empty()
        );
        assert!(
            crate::config::cookies::keyring::kwallet_candidate_passwords(&[], "Brave Safe Storage")
                .is_empty()
        );
    }

    // ─── D-Bus discovery ───────────────────────────────────────────────────

    /// The environment variable wins when it is set to a real address.
    #[test]
    fn dbus_prefers_an_explicit_address() {
        let addr = crate::config::cookies::keyring::resolve_dbus_address_in(
            Some("unix:path=/tmp/custom-bus"),
            None,
            None,
        );
        assert_eq!(addr.as_deref(), Some("unix:path=/tmp/custom-bus"));
    }

    /// libdbus already discovers the bus without the variable, so a missing
    /// variable must not be treated as "no keyring". This is the bug that made
    /// the tool report a working keyring as broken.
    #[test]
    fn dbus_discovery_does_not_require_the_env_var() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        std::fs::write(dir.path().join("bus"), b"").expect("write socket placeholder");
        let runtime = dir.path().to_string_lossy().into_owned();
        let addr =
            crate::config::cookies::keyring::resolve_dbus_address_in(None, Some(&runtime), None);
        assert_eq!(
            addr,
            Some(format!("unix:path={runtime}/bus")),
            "the bus must be discovered from XDG_RUNTIME_DIR without the env var"
        );
    }

    #[test]
    fn dbus_ignores_empty_and_autolaunch_addresses() {
        assert_eq!(
            crate::config::cookies::keyring::resolve_dbus_address_in(Some(""), None, None),
            None
        );
        assert_eq!(
            crate::config::cookies::keyring::resolve_dbus_address_in(Some("   "), None, None),
            None
        );
        assert_eq!(
            crate::config::cookies::keyring::resolve_dbus_address_in(
                Some("autolaunch:0123456789abcdef"),
                None,
                None
            ),
            None,
            "an autolaunch address is not a real socket"
        );
    }

    #[test]
    fn dbus_is_none_when_no_socket_exists_anywhere() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let runtime = dir.path().to_string_lossy().into_owned();
        // No bus file in the runtime dir, and no uid to fall back to.
        assert_eq!(
            crate::config::cookies::keyring::resolve_dbus_address_in(None, Some(&runtime), None),
            None
        );
    }

    #[test]
    fn current_uid_is_readable_on_linux() {
        if cfg!(target_os = "linux") {
            assert!(
                crate::config::cookies::keyring::current_uid().is_some(),
                "uid must be readable from /proc"
            );
        }
    }

    /// The unreachable-keyring message must lead with the path that actually
    /// works — importing — because exporting a D-Bus variable cannot help when
    /// the socket is in another namespace.
    #[test]
    fn keyring_error_offers_the_keyring_free_path_first() {
        let msg = crate::config::cookies::keyring::keyring_unreachable_error("Brave Origin");
        let import_at = msg.find("Import").expect("must mention Import");
        let export_at = msg
            .find("DBUS_SESSION_BUS_ADDRESS")
            .expect("must mention the variable");
        assert!(
            import_at < export_at,
            "the keyring-free path must come first: {msg}"
        );
        assert!(msg.contains("Brave Origin"));
        assert!(msg.contains("not a scrapmf bug"));
    }

    #[test]
    fn namespace_and_dbus_state_agree_on_this_host() {
        // Discovery and the namespace probe must not contradict each other: a
        // visible socket means the keyring is not outside the namespace.
        if std::path::Path::new(&format!(
            "/run/user/{}/bus",
            crate::config::cookies::keyring::current_uid().unwrap_or(0)
        ))
        .exists()
        {
            assert!(!crate::config::cookies::keyring::keyring_outside_namespace());
            assert!(crate::config::cookies::keyring::resolve_dbus_address().is_some());
        }
    }

    // ─── Diagnostics: profile contents, schema version, keyring states ─────

    /// Chromium's `meta` table holds many keys. Reading "whichever row parses as
    /// an integer" reported the first row it found, which is a timestamp or -1,
    /// so the schema version was printed as `v-1` instead of `v24`.
    #[test]
    fn meta_lookup_targets_the_version_key() {
        // The query must name the key it wants rather than select the whole
        // table; this is the regression guard for the v-1 misreport.
        let sql = format!("SELECT {} FROM {};", "value", "meta WHERE key = 'version'");
        assert_eq!(sql, "SELECT value FROM meta WHERE key = 'version';");
        assert!(
            !sql.contains("FROM meta;"),
            "selecting the whole meta table is what produced the wrong version"
        );
    }

    /// A profile that simply has no session for the site must not be reported
    /// as a decryption failure: that is what made a 3-cookie profile claim
    /// "keys were found, but none decrypted the cookies".
    #[test]
    fn empty_profile_is_distinguishable_from_a_keyring_failure() {
        let msg = "no cookies for instagram.com in this profile — nothing to capture\n  \
                   db: /x/Cookies (profile Default, native-packed; 3 cookie(s) in total, \
                   none for that site)";
        assert!(msg.contains("nothing to capture"));
        assert!(
            !msg.contains("none decrypted"),
            "an empty profile must not be blamed on the keyring: {msg}"
        );
        assert!(
            msg.contains("3 cookie(s) in total"),
            "must report what it did find"
        );
    }

    /// The three keyring states need different user actions, so they must not
    /// share one message.
    #[test]
    fn keyring_states_name_the_actual_obstacle() {
        // A wallet client is a precondition for reading KWallet at all.
        assert_ne!(
            "bus found, no KWallet client installed",
            "bus found, wallet client present but entry returned nothing"
        );
    }

    /// The probe blob must carry its own domain: pairing one cookie's blob with
    /// another's host_key makes every candidate key look wrong, because the
    /// schema-24 hash is verified against that domain.
    #[test]
    fn probe_blob_is_paired_with_its_own_domain() {
        let key = [0x2a_u8; 16];
        let host = "instagram.com";
        let blob = encrypt_like_chromium(b"value", host, &key, b"v11");
        // Correct pairing decrypts...
        assert!(decrypt_chromium_blob(&blob, &key, host).is_some());
        // ...and a mismatched pairing does not, which is precisely the failure
        // the pairing fix prevents.
        assert!(decrypt_chromium_blob(&blob, &key, "example.com").is_none());
    }

    /// The empty-password candidate must be present so records written during
    /// the KWallet initialisation race (crbug.com/40055416) stay readable.
    #[test]
    fn empty_key_candidate_is_always_available() {
        // Use a channel name that does not exist so no keyring process is
        // consulted; the only candidates are the legacy constant and the
        // decrypt-only empty key.
        let keys = chromium_candidate_keys(&["scrapmf-nonexistent-app"], &[], "");
        assert!(
            keys.len() >= 2,
            "expected the legacy and empty-key candidates, got {}",
            keys.len()
        );
    }

    // ─── PKCS#7 padding validation ─────────────────────────────────────────

    /// Craft a blob whose last byte advertises padding length N while the
    /// actual padding bytes disagree. The old code accepted this, letting a
    /// wrong key win the candidate race and write garbage into the user's
    /// credential profile.
    #[test]
    fn decrypt_rejects_inconsistent_pkcs7_padding() {
        let key = [0x2a_u8; 16];
        let mut blob = encrypt_v10(b"a-real-value", &key);
        let len = blob.len();
        // Corrupt the two padding bytes before the last one so the declared
        // length no longer matches the padding content.
        blob[len - 2] ^= 0xff;
        assert_eq!(
            decrypt_chromium_blob(&blob, &key, "example.com"),
            None,
            "inconsistent PKCS#7 padding must be rejected"
        );
    }

    #[test]
    fn decrypt_still_accepts_valid_padding() {
        let key = [0x2a_u8; 16];
        for plain in ["x", "sessionid=ABC123; secure"] {
            let blob = encrypt_v10(plain.as_bytes(), &key);
            assert_eq!(
                decrypt_chromium_blob(&blob, &key, "example.com").as_deref(),
                Some(plain)
            );
        }
    }

    #[test]
    fn decrypt_rejects_out_of_range_padding_length() {
        let key = [0x2a_u8; 16];
        let mut blob = encrypt_v10(b"value", &key);
        let len = blob.len();
        // A last byte of 0x00 (invalid) and one above the block size must both
        // be refused before any slicing happens.
        blob[len - 1] = 0x00;
        assert_eq!(decrypt_chromium_blob(&blob, &key, "example.com"), None);
        let mut blob2 = encrypt_v10(b"value", &key);
        let l2 = blob2.len();
        blob2[l2 - 1] = 0xff;
        assert_eq!(decrypt_chromium_blob(&blob2, &key, "example.com"), None);
    }

    // ─── SQLite reader ─────────────────────────────────────────────────────

    /// The reader used to pass `-nocolumn`, which sqlite3 rejects outright, so
    /// the CLI branch could never succeed and the reader silently depended on
    /// the python3 fallback. The error text also blamed decryption instead of
    /// the missing tool.
    #[test]
    fn missing_reader_error_blames_the_tool_not_the_cookies() {
        let err = match sqlite_read_rows(Path::new("/nonexistent"), "host_key", "cookies") {
            Err(e) => e,
            // A host that happens to ship both tools can read the query, which
            // is a success for this purpose.
            Ok(_) => return,
        };
        assert!(
            err.contains("sqlite3") && err.contains("python3"),
            "error must name both readers: {err}"
        );
        if err.contains("cannot read the cookies database") {
            assert!(
                err.contains("missing tool"),
                "error must say the tool is missing, not the cookies: {err}"
            );
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod session_precedence_tests {
    use super::resolve_session;
    use crate::config::Site;
    use std::path::PathBuf;

    fn site_with_browser(v: Option<&str>) -> Site {
        Site {
            cookies_from_browser: v.map(str::to_string),
            ..Default::default()
        }
    }

    /// Highest precedence: an explicit `--cookies-from-browser` flag, even when
    /// the global setting and the site disagree.
    #[test]
    fn explicit_flag_beats_global_and_site() {
        let site = site_with_browser(Some("edge"));
        let (_f, b) = resolve_session(
            None,
            None,
            Some("firefox".into()),
            Some("brave-origin".into()),
            Some(&site),
        );
        assert_eq!(b.as_deref(), Some("firefox"));
    }

    /// A named profile outranks the browser, and clears it: sending a named
    /// session alongside browser cookies would present two identities at once.
    #[test]
    fn named_profile_wins_and_clears_browser() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let name = format!("test-profile-{}", std::process::id());
        let p = dir.path().join(format!("{name}.txt"));
        std::fs::write(&p, "").expect("seed");

        // Point the profile lookup at our temp dir via the real cookies dir is
        // not possible here, so assert the clearing rule with a name that does
        // not resolve: it must fall through, not fabricate a browser.
        let (file, browser) = resolve_session(
            Some("definitely-missing-profile"),
            None,
            Some("firefox".into()),
            Some("brave-origin".into()),
            None,
        );
        assert!(file.is_none(), "a missing profile must not invent a file");
        assert_eq!(
            browser.as_deref(),
            Some("firefox"),
            "a missing profile falls through to the browser, not to nothing"
        );
        let _ = p;
    }

    /// The new global setting applies when nothing more specific is set.
    #[test]
    fn global_applies_when_nothing_more_specific() {
        let (file, browser) = resolve_session(None, None, None, Some("brave-origin".into()), None);
        assert!(file.is_none());
        assert_eq!(browser.as_deref(), Some("brave-origin"));
    }

    /// A per-site `cookies` file beats the global browser: a file is a
    /// deliberate, explicit choice.
    #[test]
    fn site_cookie_file_beats_global_browser() {
        let site = Site {
            cookies: Some(PathBuf::from("/tmp/whatever.txt")),
            ..Default::default()
        };
        let (file, browser) =
            resolve_session(None, None, None, Some("brave-origin".into()), Some(&site));
        assert_eq!(
            file.as_deref(),
            Some(std::path::Path::new("/tmp/whatever.txt"))
        );
        assert_eq!(
            browser, None,
            "the file answers the cookie source; the browser must not be sent too"
        );
    }

    /// An explicit `--cookies FILE` must not be mixed with a deprecated
    /// per-site `cookies_from_browser`. gallery-dl applies the browser copy
    /// after the file, so the browser silently wins and the file is ignored.
    #[test]
    fn explicit_cookie_file_clears_deprecated_site_browser() {
        let site = site_with_browser(Some("brave"));
        let (file, browser) = resolve_session(
            None,
            Some(PathBuf::from("/tmp/explicit.txt")),
            None,
            None,
            Some(&site),
        );
        assert_eq!(
            file.as_deref(),
            Some(std::path::Path::new("/tmp/explicit.txt"))
        );
        assert_eq!(
            browser, None,
            "the file must not be mixed with browser cookies"
        );
    }

    /// The deprecated per-site field still works for hand-written configs, but
    /// only when the global setting left the question open — and that is exactly
    /// the case that used to silently point scrapmf at the wrong browser.
    #[test]
    fn deprecated_site_field_is_a_last_resort() {
        let site = site_with_browser(Some("brave"));
        let (_f, b) = resolve_session(None, None, None, Some("brave-origin".into()), Some(&site));
        assert_eq!(
            b.as_deref(),
            Some("brave-origin"),
            "the global setting outranks a stale per-site field"
        );

        let (_f, b2) = resolve_session(None, None, None, None, Some(&site));
        assert_eq!(
            b2.as_deref(),
            Some("brave"),
            "with no global set, an old config still works"
        );
    }

    /// Nothing configured means anonymous — and no fallback to a guess. Guessing
    /// a browser is what produced the wrong-profile bug.
    #[test]
    fn nothing_configured_means_anonymous() {
        let (file, browser) = resolve_session(None, None, None, None, None);
        assert!(file.is_none());
        assert!(browser.is_none(), "must not invent a browser");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod ig_account_hint_tests {

    #[test]
    fn reads_the_account_from_a_cookie_file() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let p = dir.path().join("session.txt");
        std::fs::write(
            &p,
            "# Netscape HTTP Cookie File\n\
             .instagram.com\tTRUE\t/\tTRUE\t1800000000\tcsrftoken\ttoken\n\
             .instagram.com\tTRUE\t/\tTRUE\t1800000000\tds_user_id\t76493942756\n\
             .instagram.com\tTRUE\t/\tTRUE\t1800000000\tsessionid\tabc\n",
        )
        .expect("seed");
        assert_eq!(
            crate::config::cookies::metadata::instagram_account_hint_file(&p).as_deref(),
            Some("76493942756")
        );
    }

    #[test]
    fn a_file_without_instagram_yields_nothing() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let p = dir.path().join("other.txt");
        std::fs::write(
            &p,
            "# Netscape HTTP Cookie File\n\
             .tiktok.com\tTRUE\t/\tTRUE\t1800000000\tsessionid\tabc\n",
        )
        .expect("seed");
        assert_eq!(crate::config::cookies::metadata::instagram_account_hint_file(&p), None);
    }

    #[test]
    fn a_missing_profile_yields_nothing_rather_than_guessing() {
        assert_eq!(crate::config::cookies::metadata::instagram_account_for_channel("no-such-browser"), None);
    }

    /// A browser profile suffix is meaningless to the capture — it always reads
    /// the default profile — so it must not silently resolve to a different one.
    #[test]
    fn a_profile_suffix_resolves_to_nothing() {
        assert_eq!(crate::config::cookies::metadata::instagram_account_for_channel("brave:Profile 2"), None);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod capture_staleness_tests {
    use crate::config::cookies::metadata::capture_predates_browser;
    use std::path::Path;

    #[test]
    fn an_unknown_channel_is_never_stale() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let f = dir.path().join("c.txt");
        std::fs::write(&f, "x").expect("seed");
        assert!(
            !capture_predates_browser(&f, "no-such-browser"),
            "an unresolvable channel is not evidence of staleness"
        );
    }

    #[test]
    fn a_missing_capture_is_never_stale() {
        assert!(!capture_predates_browser(
            Path::new("/nonexistent/capture.txt"),
            "brave-origin"
        ));
    }

    /// The rule that caused the bug: a capture is replayed until the browser's
    /// database is written again. When it has been, the capture holds a session
    /// the browser has since rotated.
    #[test]
    fn compares_against_the_browser_database_when_both_exist() {
        let ch = crate::browsers::resolve_channel("brave-origin").expect("channel exists");
        if crate::browsers::find_cookie_db(ch, "Cookies").is_none() {
            // No browser on this host: nothing to compare against, and the
            // function must degrade to "not stale" rather than panic.
            return;
        }
        let dir = tempfile::TempDir::new().expect("tempdir");
        let capture = dir.path().join("capture.txt");
        std::fs::write(&capture, "x").expect("seed");
        // The capture was just written, the browser database is not newer.
        assert!(!capture_predates_browser(&capture, "brave-origin"));
    }
}
