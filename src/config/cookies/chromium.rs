use std::path::PathBuf;

use super::{StoredCookie, domains_for_site, save_profile, to_netscape_with_source};

pub(crate) struct ChromiumPaths {
    cookies_db: PathBuf,
    /// Secret Service `application` attribute candidates, most likely first.
    secret_apps: &'static [&'static str],
    /// KWallet folders to probe, most likely first.
    kwallet_folders: &'static [&'static str],
    /// KWallet entry holding the safe-storage key.
    kwallet_key: &'static str,
    /// Profile the DB came from (`Default`, `Profile 2`, …).
    profile: String,
    /// Packaging that supplied it: `native`, `flatpak`, `snap`.
    origin: &'static str,
    /// Channel display name, for diagnostics.
    display: &'static str,
}

/// Resolve a browser label ("Brave", "Brave Origin", "Chrome", …) to its cookie
/// database. Delegates path resolution to [`crate::browsers`] so the capture
/// path and `--cookies-from-browser` detection can never drift again.
pub(crate) fn chromium_paths(browser: &str) -> Option<ChromiumPaths> {
    let ch = crate::browsers::resolve_channel(browser)?;
    let db = crate::browsers::find_cookie_db(ch, "Cookies")?;
    Some(ChromiumPaths {
        cookies_db: db.path,
        secret_apps: ch.secret_apps,
        kwallet_folders: ch.kwallet_folders,
        kwallet_key: ch.kwallet_key,
        profile: db.profile,
        origin: db.origin,
        display: ch.display,
    })
}

/// Resolve the D-Bus session bus address, or `None` when there is no socket to
/// talk to.
///
/// `DBUS_SESSION_BUS_ADDRESS` is **not** required: libdbus already falls back to
/// the systemd user socket, so `secret-tool` and `kwalletctl6` find the bus
/// without it. A previous version treated the missing variable as proof that
/// the keyring was unreachable, which reported a working bus as broken and
/// sent users to export a variable that was never the problem.
///
/// We still resolve the address ourselves for two reasons: to report the real
/// state instead of guessing, and to inject it into the helper processes, which
/// is what lets a keyring work from a shell that never inherited it.
///
/// Pure: the inputs are passed in rather than read from the environment, so
/// this is testable without mutating process state (which needs `unsafe` on
/// Rust 2024, and this crate forbids unsafe).
pub(crate) fn resolve_dbus_address_in(
    explicit: Option<&str>,
    runtime_dir: Option<&str>,
    uid: Option<u32>,
) -> Option<String> {
    let usable = |addr: &str| -> bool {
        let addr = addr.trim();
        !addr.is_empty() && !addr.contains("autolaunch:")
    };

    if let Some(addr) = explicit.map(str::trim).filter(|a| usable(a)) {
        return Some(addr.to_string());
    }
    // systemd exports XDG_RUNTIME_DIR and places the bus beside it.
    if let Some(dir) = runtime_dir.map(str::trim).filter(|d| !d.is_empty()) {
        let candidate = format!("unix:path={dir}/bus");
        if std::path::Path::new(&format!("{dir}/bus")).exists() {
            return Some(candidate);
        }
    }
    // Fall back to the conventional systemd location, deriving the uid from
    // /proc/self/status. Absent inside a chroot or a bare TTY — which is exactly
    // the case worth distinguishing in the error message.
    if let Some(uid) = uid {
        let dir = format!("/run/user/{uid}");
        if std::path::Path::new(&format!("{dir}/bus")).exists() {
            return Some(format!("unix:path={dir}/bus"));
        }
    }
    None
}

/// Real uid of this process, read from `/proc/self/status`.
pub(crate) fn current_uid() -> Option<u32> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| {
        let rest = line.strip_prefix("Uid:")?;
        rest.split_whitespace().next()?.parse().ok()
    })
}

/// The D-Bus session bus address, if one is reachable from this process.
pub(crate) fn resolve_dbus_address() -> Option<String> {
    resolve_dbus_address_in(
        std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().as_deref(),
        std::env::var("XDG_RUNTIME_DIR").ok().as_deref(),
        current_uid(),
    )
}

/// Whether the conventional per-user bus socket is visible from here.
///
/// False inside a chroot or a bare TTY, where the keyring daemon lives in the
/// host namespace and simply cannot be reached — a fact no amount of code in
/// scrapmf can change, and one worth stating plainly instead of blaming the
/// browser's password.
pub(crate) fn keyring_outside_namespace() -> bool {
    match current_uid() {
        Some(uid) => !std::path::Path::new(&format!("/run/user/{uid}/bus")).exists(),
        None => false,
    }
}

/// Public wrappers so `doctor` can report the real D-Bus state without
/// duplicating the discovery logic (and its reasoning) here.
pub fn resolve_dbus_address_for_doctor() -> Option<String> {
    resolve_dbus_address()
}

pub fn keyring_outside_namespace_for_doctor() -> bool {
    keyring_outside_namespace()
}

/// Actionable message for a keyring that cannot be reached at all.
///
/// The advice is ordered by what actually works. In a chroot, exporting
/// `DBUS_SESSION_BUS_ADDRESS` changes nothing — the socket is in the host
/// namespace — so the keyring-free import path is offered first, and the chroot
/// case is named explicitly instead of being lumped in with "no D-Bus".
#[allow(dead_code)]
pub(crate) fn keyring_unreachable_error(display: &str) -> String {
    use crate::error_report::ErrorReport;
    let cause = if keyring_outside_namespace() {
        format!(
            "the D-Bus socket /run/user/<uid>/bus is not visible from here — this looks \
             like a chroot, container or bare TTY, and the keyring daemon runs in the \
             host session, so {display}'s encrypted cookies cannot be decrypted"
        )
    } else {
        format!(
            "no D-Bus session bus is reachable, so {display}'s encrypted cookies cannot \
             be decrypted"
        )
    };
    ErrorReport::new(cause)
        .context("display", display)
        .step(format!(
            "skip the keyring entirely — in {display} install \"Get cookies.txt LOCALLY\", \
             log in, Export, then Configuration -> Cookie profiles -> Import -> From file"
        ))
        .step(
            "outside a chroot, run scrapmf from your desktop session, or set \
             DBUS_SESSION_BUS_ADDRESS=\"unix:path=/run/user/$UID/bus\" (uid from 'id -u')",
        )
        .note("this is an environment problem, not a scrapmf bug; libsecret and KWallet are both D-Bus clients")
        .to_string()
}

/// KWallet client binaries, newest generation first. `kwallet-query` is the
/// legacy KDE 4 tool and is absent on a modern Plasma 6 install, which ships
/// `kwalletctl6`; the legacy name is kept last so old systems still work.
const KWALLET_BINARIES: &[&str] = crate::browsers::KWALLET_CLIENTS;

/// Probe KWallet for a channel's safe-storage password.
///
/// The KWallet folder is **per product** (`Brave Keys`, `Chrome Keys`,
/// `Chromium Keys`, …), not shared. An earlier version hardcoded
/// `"Chromium Keys"` for every browser, so on KDE a Brave install returned an
/// empty string, the only surviving candidate was the legacy `"peanuts"`
/// constant — which Chromium uses exclusively for `v10` — and every `v11`
/// cookie failed to decrypt with "no cookies could be decrypted".
///
/// All (binary × folder) combinations are probed and deduplicated, so this
/// works across KDE 5 and 6 without the caller having to know which generation
/// is installed.
pub(crate) fn kwallet_candidate_passwords(folders: &[&str], entry: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if entry.is_empty() || folders.is_empty() {
        return out;
    }
    for bin in KWALLET_BINARIES {
        let Ok(bin_path) = which::which(bin) else {
            continue;
        };
        for folder in folders {
            for args in [
                vec!["kdewallet", "-f", folder, "-r", entry],
                vec!["kdewallet", "--folder", folder, "--read-password", entry],
            ] {
                let mut cmd = std::process::Command::new(&bin_path);
                cmd.args(&args);
                // Hand the child a bus address explicitly. kwalletctl is a D-Bus
                // client, and a shell that never inherited the session
                // environment would otherwise leave it hunting for a socket it
                // could have been told about.
                if let Some(addr) = resolve_dbus_address() {
                    cmd.env("DBUS_SESSION_BUS_ADDRESS", addr);
                }
                let Ok(output) = cmd.output() else {
                    continue;
                };
                if !output.status.success() {
                    continue;
                }
                let secret = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !secret.is_empty() && !out.contains(&secret) {
                    out.push(secret);
                }
            }
        }
    }
    out
}

/// Candidate passwords for the browser's cookie key, most likely first:
/// Secret Service → KWallet → legacy "peanuts".
///
/// Secret Service lookup: Chromium registers the item with an `application`
/// attribute (and an `xdg:schema`). Schema v2 stores the secret base64-encoded,
/// so both the decoded and the raw form are tried. Which `application` value a
/// channel uses varies by build (Brave Origin is de-branded and has used both
/// `brave` and `brave-origin`), so every candidate is probed.
/// Secret Service schema Chromium registers its safe-storage item under.
const LIBRECRYPT_SCHEMA: &str = "chrome_libsecret_os_crypt_password_v2";

pub(crate) fn chromium_candidate_passwords(
    secret_apps: &[&str],
    kwallet_folders: &[&str],
    kwallet_key: &str,
) -> Vec<String> {
    use base64::Engine;
    let mut out: Vec<String> = Vec::new();

    for app in secret_apps {
        // The schema-qualified lookup is the documented one; the bare lookup
        // is kept as a fallback because older Chromium builds and some
        // keyring daemons register the item without the schema attribute.
        for args in [
            vec![
                "lookup",
                "application",
                app,
                "xdg:schema",
                LIBRECRYPT_SCHEMA,
            ],
            vec!["lookup", "application", app],
        ] {
            let mut cmd = std::process::Command::new("secret-tool");
            cmd.args(&args);
            // Same reasoning as kwalletctl: tell the child where the bus is
            // rather than relying on the environment we may not have inherited.
            if let Some(addr) = resolve_dbus_address() {
                cmd.env("DBUS_SESSION_BUS_ADDRESS", addr);
            }
            let Ok(output) = cmd.output() else {
                break;
            };
            if !output.status.success() {
                continue;
            }
            let secret = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if secret.is_empty() {
                continue;
            }
            // Schema v2 stores the secret base64-encoded, so both the decoded
            // and the raw form are tried.
            if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(secret.as_bytes())
                && let Ok(txt) = String::from_utf8(decoded)
                && !out.contains(&txt)
            {
                out.push(txt);
            }
            if !out.contains(&secret) {
                out.push(secret);
            }
            break;
        }
    }

    // macOS Keychain: Chromium stores its safe-storage password as a generic
    // password whose service name is the channel's kwallet_key (e.g.
    // "Chrome Safe Storage", "Brave Safe Storage"). `security` is always
    // available on macOS.
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("security");
        cmd.args(["find-generic-password", "-s", kwallet_key, "-w"]);
        if let Ok(output) = cmd.output()
            && output.status.success()
        {
            let secret = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !secret.is_empty() && !out.contains(&secret) {
                out.push(secret);
            }
        }
    }

    // KWallet fallback (KDE, where kwalletd is the keyring provider).
    #[cfg(not(target_os = "macos"))]
    for pw in kwallet_candidate_passwords(kwallet_folders, kwallet_key) {
        if !out.contains(&pw) {
            out.push(pw);
        }
    }
    // Legacy Chromium constant. Only ever used for `v10` blobs, but it is a
    // cheap extra candidate when the browser fell back to a plaintext store.
    if !out.iter().any(|p| p == "peanuts") {
        out.push("peanuts".to_string());
    }
    out
}

/// Derive candidate AES-128 keys: PBKDF2-SHA1(password, salt "saltysalt",
/// 1 iteration, 16 bytes) — one key per distinct password candidate.
///
/// The empty-string candidate is included because Chromium retries a failed
/// `v10`/`v11` decryption with `kEmptyKey = PBKDF2("", "saltysalt", 1, 16)` to
/// recover records written during a KWallet initialisation race
/// (crbug.com/40055416). It is decrypt-only — Chromium never encrypts with it.
pub(crate) fn chromium_candidate_keys(
    secret_apps: &[&str],
    kwallet_folders: &[&str],
    kwallet_key: &str,
) -> Vec<[u8; 16]> {
    use pbkdf2::pbkdf2_hmac;
    use sha1::Sha1;

    let mut passwords = chromium_candidate_passwords(secret_apps, kwallet_folders, kwallet_key);
    if !passwords.iter().any(|p| p.is_empty()) {
        passwords.push(String::new());
    }

    let mut keys: Vec<[u8; 16]> = Vec::new();
    for pw in &passwords {
        let mut key = [0u8; 16];
        pbkdf2_hmac::<Sha1>(pw.as_bytes(), b"saltysalt", 1, &mut key);
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// Strip Chromium's `SHA-256(host_key)` domain-binding prefix.
///
/// Cookie-database schema 24 (2024-08-15) prepends the raw 32-byte digest of
/// the cookie's domain to the plaintext before encrypting, and verifies it on
/// load. The presence of that prefix is governed by the *schema version*, not
/// by the `v10`/`v11` prefix, so deciding from the prefix alone is wrong in both
/// directions: a `v10` blob on a v24 database keeps the hash and fails to parse,
/// and a `v11` blob from an older database has 32 bytes of real value truncated.
///
/// Deciding by content instead is both simpler and safer: strip only when the
/// first 32 bytes really are the digest of this cookie's domain. That keeps
/// legitimate values of 32 bytes or more intact, and surfaces a value moved
/// between domains rather than silently accepting it.
#[allow(dead_code)]
pub(crate) fn strip_domain_hash<'a>(plaintext: &'a [u8], host_key: &str) -> &'a [u8] {
    use sha2::{Digest, Sha256};
    const DOMAIN_HASH_LEN: usize = 32;
    if plaintext.len() < DOMAIN_HASH_LEN {
        return plaintext;
    }
    let expected = Sha256::digest(host_key.as_bytes());
    if plaintext[..DOMAIN_HASH_LEN] == expected[..] {
        &plaintext[DOMAIN_HASH_LEN..]
    } else {
        plaintext
    }
}

/// Decrypt a v10/v11 blob: AES-128-CBC with an IV of 16 spaces, PKCS#7 padding
/// verified byte by byte, and Chromium's domain-binding prefix removed when the
/// plaintext really carries it.
///
/// `host_key` is the cookie's domain as stored in the database (`host_key`
/// column verbatim, leading dot included) and is only used to verify the
/// optional 32-byte prefix, so a wrong caller can never truncate a value.
#[allow(dead_code)]
pub(crate) fn decrypt_chromium_blob(blob: &[u8], key: &[u8; 16], host_key: &str) -> Option<String> {
    use aes::Aes128;
    use aes::cipher::{Array, BlockCipherDecrypt, KeyInit};

    if blob.len() < 19 {
        // "vNN" prefix + at least one 16-byte block
        return None;
    }
    let (version, rest) = blob.split_at(3);
    if version != b"v10" && version != b"v11" || rest.len() % 16 != 0 {
        return None;
    }

    // Manual CBC: AES-decode each block then XOR with the previous ciphertext.
    let cipher = Aes128::new(key.into());
    let mut plain = Vec::with_capacity(rest.len());
    let mut prev: [u8; 16] = [b' '; 16];
    for chunk in rest.as_chunks::<16>().0 {
        let mut block = Array::from(*chunk);
        cipher.decrypt_block(&mut block);
        for i in 0..16 {
            plain.push(block[i] ^ prev[i]);
        }
        prev.copy_from_slice(chunk);
    }

    // Strip and *verify* PKCS#7 padding.
    //
    // The previous code only checked the LENGTH implied by the last byte and
    // never compared the padding bytes themselves. A wrong key therefore
    // "validated" with probability 16/255 ≈ 6.3% instead of the true ~1/256,
    // and since `capture_chromium` picks the first candidate key that
    // decrypts *anything*, a wrong key could be accepted and its garbage
    // written into the user's credential profile. Comparing every padding
    // byte makes a false accept ~400x less likely.
    let pad = *plain.last()? as usize;
    if pad == 0 || pad > 16 || pad > plain.len() {
        return None;
    }
    if plain[plain.len() - pad..]
        .iter()
        .any(|b| *b as usize != pad)
    {
        return None;
    }
    // Chromium schema 24+ prepends SHA256(host_key) to the plaintext. Verified
    // against the real domain rather than assumed from the v10/v11 prefix.
    let stripped = strip_domain_hash(&plain[..plain.len() - pad], host_key);
    String::from_utf8(stripped.to_vec()).ok()
}

/// Windows FILETIME (1601 epoch, microseconds) → Unix seconds. ≤0 → session.
pub(crate) fn chromium_time_to_unix(expires_utc_micros: i64) -> i64 {
    const EPOCH_DIFF_SECS: i64 = 11_644_473_600;
    if expires_utc_micros <= 0 {
        return 0;
    }
    expires_utc_micros / 1_000_000 - EPOCH_DIFF_SECS
}

/// Extract cookies for `domains` from a Chromium-family browser and save them
/// as a new profile. Returns (path, count).
/// Locate the browser's `Local State` file from a cookie DB path.
#[cfg(windows)]
pub(crate) fn local_state_path(cookies_db: &std::path::Path) -> Option<std::path::PathBuf> {
    // Normalize mixed separators (/ and \) that appear in paths coming
    // from gallery-dl or browsers on Windows.
    let normalized = cookies_db.to_string_lossy().replace('/', "\\");
    let path = std::path::Path::new(&normalized);
    for anc in path.ancestors() {
        if anc.file_name().and_then(|n| n.to_str()) == Some("User Data") {
            return Some(anc.join("Local State"));
        }
    }
    None
}

/// Recover the Chromium safe-storage key on Windows via DPAPI (current user).
///
/// Uses Python + ctypes to call CryptUnprotectData exactly the way gallery-dl
/// does, guaranteeing the same code path that already works in the user's venv.
#[cfg(windows)]
pub(crate) fn recover_chromium_key_windows(
    local_state_path: &std::path::Path,
) -> Result<chromium_safestorage_core::RecoveredKey, String> {
    let content = std::fs::read_to_string(local_state_path).map_err(|e| {
        format!(
            "cannot read Local State {}: {e}",
            local_state_path.display()
        )
    })?;
    let json: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| format!("invalid Local State JSON: {e}"))?;
    let encrypted_key_b64 = json
        .get("os_crypt")
        .and_then(|o| o.get("encrypted_key"))
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "no os_crypt.encrypted_key in Local State".to_string())?;

    // Validate the prefix early.
    use base64::Engine;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encrypted_key_b64)
        .map_err(|e| format!("invalid base64 in encrypted_key: {e}"))?;
    if !decoded.starts_with(b"DPAPI") {
        return Err("invalid Local State key: missing DPAPI prefix".to_string());
    }

    // Resolve Python binary: prefer the scrapmf venv, then PATH.
    let python = resolve_python_binary();

    let ps = r#"
import base64, json, ctypes, sys
from ctypes.wintypes import DWORD

def main():
    local_state_path = sys.argv[1]
    with open(local_state_path, encoding='utf-8') as f:
        data = json.load(f)
    encrypted_key = base64.b64decode(data['os_crypt']['encrypted_key'])
    prefix = b'DPAPI'
    if not encrypted_key.startswith(prefix):
        print('ERROR: invalid prefix', file=sys.stderr)
        sys.exit(1)
    blob = encrypted_key[len(prefix):]

    class DATA_BLOB(ctypes.Structure):
        _fields_ = [('cbData', DWORD), ('pbData', ctypes.POINTER(ctypes.c_char))]

    buffer = ctypes.create_string_buffer(blob)
    blob_in = DATA_BLOB(len(blob), buffer)
    blob_out = DATA_BLOB()
    ret = ctypes.windll.crypt32.CryptUnprotectData(
        ctypes.byref(blob_in), None, None, None, None, 0, ctypes.byref(blob_out))
    if not ret:
        err = ctypes.GetLastError()
        print(f'ERROR: CryptUnprotectData failed (error {err})', file=sys.stderr)
        sys.exit(1)

    result = ctypes.string_at(blob_out.pbData, blob_out.cbData)
    ctypes.windll.kernel32.LocalFree(blob_out.pbData)
    print(base64.b64encode(result).decode())

if __name__ == '__main__':
    main()
"#;

    let output = std::process::Command::new(&python)
        .arg("-c")
        .arg(ps)
        .arg(local_state_path)
        .output()
        .map_err(|e| format!("failed to run Python ({}): {e}", python.display()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Python DPAPI failed: {}", stderr.trim()));
    }

    let key_b64 = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if key_b64.is_empty() {
        return Err("Python returned empty key".to_string());
    }

    let key_bytes = base64::engine::general_purpose::STANDARD
        .decode(&key_b64)
        .map_err(|e| format!("invalid base64 from Python: {e}"))?;

    let key: [u8; 32] = key_bytes
        .as_slice()
        .try_into()
        .map_err(|_| format!("DPAPI returned {} bytes, expected 32", key_bytes.len()))?;
    use zeroize::Zeroize;
    let mut kb = key_bytes;
    kb.zeroize();

    Ok(chromium_safestorage_core::RecoveredKey::Aes256Gcm(key))
}

/// Resolve the Python binary: prefer the scrapmf venv, then PATH.
#[cfg(windows)]
pub(crate) fn resolve_python_binary() -> std::path::PathBuf {
    // 1. scrapmf venv
    if let Some(data_dir) = dirs::data_dir() {
        let venv_python = data_dir
            .join("scrapmf")
            .join("venv")
            .join("Scripts")
            .join("python.exe");
        if venv_python.is_file() {
            return venv_python;
        }
    }
    // 2. PATH
    if let Ok(p) = which::which("python") {
        return p;
    }
    if let Ok(p) = which::which("python3") {
        return p;
    }
    std::path::PathBuf::from("python")
}

/// Whether `browser` is installed as a Flatpak on this machine.
///
/// Flatpak browsers keep their profile under `~/.var/app/<flatpak_id>` and
/// their runtime Python is not visible to the host, so `browser-cookie3`
/// (used by the tiktok/threads plugins' `--cookies-from-browser`) cannot
/// read them. scrapmf captures their cookies directly instead.
pub fn is_flatpak_browser(browser: &str) -> bool {
    let Some(ch) = crate::browsers::resolve_channel(browser) else {
        return false;
    };
    let Some(fp_id) = ch.flatpak_id else {
        return false;
    };
    let Some(home) = crate::browsers::home() else {
        return false;
    };
    home.join(".var").join("app").join(fp_id).is_dir()
}

pub fn capture_chromium(
    browser: &str,
    sites: &[String],
    profile_name: &str,
) -> Result<(PathBuf, usize), String> {
    if sites.is_empty() {
        return Err("no networks selected".to_string());
    }
    let domains: Vec<&str> = sites
        .iter()
        .flat_map(|s| domains_for_site(s))
        .copied()
        .collect();

    let paths =
        chromium_paths(browser).ok_or_else(|| format!("unsupported browser '{browser}'"))?;
    if !paths.cookies_db.is_file() {
        return Err(format!(
            "cookies database not found for {} at {}",
            paths.display,
            paths.cookies_db.display()
        ));
    }
    // A v11 cookie DB is only decryptable through the OS keyring, and every
    // keyring backend on Linux is a D-Bus client. Whether the DB actually needs
    // the keyring is determined below, once the rows are read, so a v10/plain
    // database keeps working on a machine with no D-Bus.
    #[cfg(windows)]
    let win_key_result = match local_state_path(&paths.cookies_db) {
        Some(p) => Some(recover_chromium_key_windows(&p)),
        None => Some(Err(format!(
            "Local State not found: could not locate 'User Data' directory from {}",
            paths.cookies_db.display()
        ))),
    };
    #[cfg(windows)]
    if let Some(Err(e)) = &win_key_result {
        return Err(format!(
            "Windows cookie capture failed for {} (profile {}, {}-packed)\n  \
             db: {}\n  \
             DPAPI error: {e}\n  \
             hint: run scrapmf as the same Windows user that owns the browser profile,\n  \
             and verify Local State exists at the expected path",
            paths.display,
            if paths.profile.is_empty() {
                "-"
            } else {
                &paths.profile
            },
            paths.origin,
            paths.cookies_db.display(),
        ));
    }
    #[cfg(windows)]
    let win_key: Option<chromium_safestorage_core::RecoveredKey> =
        win_key_result.and_then(|r| r.ok());

    #[cfg(not(windows))]
    let candidate_keys =
        chromium_candidate_keys(paths.secret_apps, paths.kwallet_folders, paths.kwallet_key);
    #[cfg(windows)]
    let _candidate_keys: Vec<[u8; 16]> = Vec::new();

    // Copy into a private, randomly-named temp directory (0o700) so other
    // users cannot guess or pre-create the path (symlink/TOCTOU hardening).
    let tmp_dir = tempfile::TempDir::new().map_err(|e| format!("create temp dir: {e}"))?;
    let tmp = tmp_dir.path().join("cookies.sqlite");
    crate::config::fs::restrict_perms(tmp_dir.path(), true);
    // Robust copy: browsers keep the DB (and its -wal/-shm sidecars) open and
    // locked on Windows, so a plain copy can fail with a sharing violation or
    // produce an incomplete snapshot. Retry a few times with backoff, and copy
    // the sidecars too when present.
    let mut copy_ok = false;
    for attempt in 0..5 {
        if std::fs::copy(&paths.cookies_db, &tmp).is_ok() {
            copy_ok = true;
            break;
        }
        if attempt < 4 {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
    if !copy_ok {
        return Err(format!(
            "could not copy cookies database (browser may be running and locking it): {}",
            paths.cookies_db.display()
        ));
    }
    for suffix in ["-wal", "-shm"] {
        let side = paths.cookies_db.with_file_name(format!(
            "{}{}",
            paths
                .cookies_db
                .file_name()
                .unwrap_or_default()
                .to_string_lossy(),
            suffix
        ));
        if side.is_file() {
            let side_tmp = tmp.with_file_name(format!(
                "{}{}",
                tmp.file_name().unwrap_or_default().to_string_lossy(),
                suffix
            ));
            let _ = std::fs::copy(&side, &side_tmp);
        }
    }

    let result = (|| {
        // encrypted_value read as HEX so it survives the TSV pipe.
        let rows: Vec<Vec<String>> = crate::config::cookies::firefox::sqlite_read_rows(
            &tmp,
            "host_key,name,hex(COALESCE(encrypted_value,'')),value,path,expires_utc,is_secure,is_httponly",
            "cookies",
        )?;

        // Cookie-database schema version. 24 (2024-08-15) introduced the
        // domain-binding hash, so reporting it turns "none decrypted" from a
        // guess into a diagnosis. The `meta` table holds many keys, so the
        // lookup must name the one it wants: reading whichever row parses as an
        // integer reported whatever row happened to come first (a timestamp,
        // or -1) as the schema version.
        let meta_version: Option<i64> =
            crate::config::cookies::firefox::sqlite_read_rows(&tmp, "value", "meta WHERE key = 'version'")
                .ok()
                .and_then(|meta| {
                    meta.iter()
                        .find(|r| r.len() == 1)
                        .and_then(|r| r[0].parse::<i64>().ok())
                });
        let has_domain_hash = meta_version.is_some_and(|v| v >= 24);

        let mut filtered: Vec<StoredCookie> = Vec::new();
        // The probe blob and the host it belongs to must travel together. The
        // domain is what verifies the schema-24 hash, so pairing a blob with a
        // different cookie's domain makes every candidate key look wrong.
        let mut first_blob: Option<(Vec<u8>, String)> = None;
        for row in rows {
            if row.len() != 8 {
                continue;
            }
            let host_key = row[0].clone();
            let name = row[1].clone();
            let encrypted_hex = &row[2];
            let plain_value = row[3].clone();
            let path = row[4].clone();
            let expires_utc: i64 = row[5].parse().unwrap_or(0);
            let secure = row[6] == "1";
            let http_only = row[7] == "1";

            if !domains
                .iter()
                .any(|d| host_key == *d || host_key.ends_with(&format!(".{d}")))
            {
                continue;
            }
            let encrypted_value: Vec<u8> = if encrypted_hex.is_empty() {
                Vec::new()
            } else {
                hex::decode(encrypted_hex).unwrap_or_default()
            };
            if plain_value.is_empty() && first_blob.is_none() && !encrypted_value.is_empty() {
                first_blob = Some((encrypted_value.clone(), host_key.clone()));
            }
            filtered.push(StoredCookie {
                domain: host_key.clone(),
                include_subdomains: host_key.starts_with('.'),
                path,
                secure,
                expires: chromium_time_to_unix(expires_utc),
                name,
                value: plain_value,
                http_only,
                encrypted_value,
            });
        }

        // Whether this profile holds anything at all for the requested sites.
        // A profile with no matching cookies must not be reported as a
        // decryption failure — that sends the user hunting for a keyring problem
        // that does not exist, and it is the exact case behind "keys were
        // found, but none decrypted" on a profile with zero cookies for the site.
        let matching_cookies = filtered.len();
        let matching_encrypted = filtered
            .iter()
            .filter(|c| !c.encrypted_value.is_empty())
            .count();
        tracing::debug!(
            matching_cookies,
            matching_encrypted,
            meta_version,
            "cookie profile scan"
        );

        // `v11` blobs need the OS keyring. The keyring is not always reachable
        // — a chroot or bare TTY has no session bus — but the capture is still
        // attempted, because libdbus discovers the bus on its own and an
        // earlier version aborted here on the *absence of an environment
        // variable*, reporting a working bus as broken. If nothing decrypts, the
        // report below states what was actually reachable.
        let needs_keyring = first_blob
            .as_ref()
            .is_some_and(|(b, _)| b.starts_with(b"v11") || b.starts_with(b"v12"));
        #[cfg(not(windows))]
        if needs_keyring {
            tracing::debug!(
                bus = resolve_dbus_address().is_some(),
                candidates = candidate_keys.len(),
                "cookie DB is keyring-encrypted"
            );
        }
        #[cfg(windows)]
        let _ = needs_keyring;

        // win_key resolved earlier (and any failure already returned).

        // Pick the candidate key by decrypting the probe cookie. Keyring schema
        // v1/v2/legacy derive different keys from the same entry, so the winner
        // is decided by trial rather than assumption. The blob and its own
        // domain come from the same `first_blob`, never from a second search.
        #[cfg(not(windows))]
        let working_key: Option<[u8; 16]> = first_blob.as_ref().and_then(|(blob, host)| {
            candidate_keys
                .iter()
                .find(|k| decrypt_chromium_blob(blob, k, host).is_some())
                .copied()
        });
        #[cfg(windows)]
        let _working_key: Option<[u8; 16]> = None;

        let mut cookies = Vec::new();
        for mut cookie in filtered {
            if cookie.value.is_empty() && !cookie.encrypted_value.is_empty() {
                #[cfg(windows)]
                {
                    let mut decrypted = false;
                    if let Some(key) = &win_key {
                        if let Ok(plain) = key.decrypt_cookie(&cookie.encrypted_value) {
                            let stripped = chromium_safestorage_core::strip_domain_hash(
                                &plain,
                                cookie.domain.as_bytes(),
                            );
                            if let Ok(v) = String::from_utf8(stripped.to_vec()) {
                                cookie.value = v;
                                decrypted = true;
                            }
                        }
                    }
                    if !decrypted {
                        continue;
                    }
                }
                #[cfg(not(windows))]
                {
                    match working_key.as_ref().and_then(|k| {
                        decrypt_chromium_blob(&cookie.encrypted_value, k, &cookie.domain)
                    }) {
                        Some(v) => cookie.value = v,
                        // A cookie that fails with the winning key is skipped
                        // rather than aborting the capture: one malformed row must
                        // not cost the user every other cookie for that site.
                        None => continue,
                    }
                }
            }
            cookies.push(cookie);
        }

        if cookies.is_empty() {
            // Nothing to decrypt is not a decryption failure. A profile that
            // simply has no session for the requested site used to be reported
            // as a keyring problem, which sent the user hunting for a broken
            // wallet that was fine all along. Report it as what it is.
            if matching_cookies == 0 {
                let total = crate::config::cookies::firefox::sqlite_read_rows(&tmp, "COUNT(*)", "cookies")
                    .ok()
                    .and_then(|r| {
                        r.first()
                            .and_then(|c| c.first().and_then(|n| n.parse().ok()))
                    })
                    .unwrap_or(0);
                return Err(format!(
                    "no cookies for {} in this profile — nothing to capture\n  \
                     db: {} (profile {}, {}-packed; {total} cookie(s) in total, none for that site)\n  \
                     help: log in to the site in {}, then capture again\n  \
                     help: or capture from a different browser/profile that has the session",
                    domains.join(", "),
                    paths.cookies_db.display(),
                    if paths.profile.is_empty() {
                        "-"
                    } else {
                        &paths.profile
                    },
                    paths.origin,
                    paths.display,
                ));
            }
            if matching_encrypted == 0 {
                return Err(format!(
                    "the {matching_cookies} cookie(s) this profile holds for {} are stored in \
                     plain text, and none carry a session for that site\n  \
                     db: {} (profile {}, {}-packed)\n  \
                     help: log in to the site in {} so the browser stores a session, \
                     then capture again",
                    domains.join(", "),
                    paths.cookies_db.display(),
                    if paths.profile.is_empty() {
                        "-"
                    } else {
                        &paths.profile
                    },
                    paths.origin,
                    paths.display,
                ));
            }
            #[cfg(not(windows))]
            let kwallet_bins: Vec<&str> = KWALLET_BINARIES
                .iter()
                .copied()
                .filter(|b| which::which(b).is_ok())
                .collect();
            #[cfg(not(windows))]
            let secret_tool = if which::which("secret-tool").is_ok() {
                "found"
            } else {
                "not-found"
            };
            // Report what was actually reachable, in the order that decides the
            // next action. Inferring the cause from a missing environment
            // variable — rather than from the bus and the wallet themselves —
            // is what made an earlier version of this message report a working
            // keyring as broken.
            #[cfg(not(windows))]
            let bus = resolve_dbus_address();
            #[cfg(not(windows))]
            let wallet_client_present = !kwallet_bins.is_empty();
            #[cfg(not(windows))]
            let keyring_state = match (&bus, needs_keyring, candidate_keys.is_empty()) {
                (None, true, _) if keyring_outside_namespace() => {
                    "the D-Bus socket /run/user/<uid>/bus is not visible here (chroot, \
                     container or bare TTY) — the keyring runs in the host session"
                        .to_string()
                }
                (None, true, _) => {
                    "no D-Bus session bus is reachable from this process".to_string()
                }
                (Some(addr), _, true) if !wallet_client_present => format!(
                    "bus found at {addr}, but no KWallet client is installed to read it \
                     (install the kwallet package, or rely on secret-tool)"
                ),
                (Some(addr), _, true) => format!(
                    "bus found at {addr} and a KWallet client is available, but the safe-storage \
                     entry returned nothing — the wallet is locked, or the entry was never \
                     created (open the browser once, then unlock the wallet)"
                ),
                (Some(_), _, false) => {
                    "keys were found, but none decrypted these cookies — the safe-storage entry \
                     belongs to a different profile than the one selected"
                        .to_string()
                }
                (None, false, _) => {
                    "the cookie database is not keyring-encrypted, so the keyring is not the \
                     cause"
                        .to_string()
                }
            };
            #[cfg(windows)]
            let tried = format!(
                "Windows cookie capture failed for {} (profile {}, {}-packed)\n  \
                 db: {} (cookie schema v{}, {matching_encrypted} encrypted cookie(s) for this site)\n  \
                 note: if the browser is Chrome/Brave 127+ the cookies use app-bound encryption,\n  \
                 which cannot be unlocked from outside the browser; in that case import manually\n  \
                 (Get cookies.txt LOCALLY -> Export) or use Firefox",
                paths.display,
                if paths.profile.is_empty() {
                    "-"
                } else {
                    &paths.profile
                },
                paths.origin,
                paths.cookies_db.display(),
                meta_version.map_or("unknown".to_string(), |v| v.to_string()),
            );
            #[cfg(not(windows))]
            let tried = format!(
                "tried {} key(s) for {} · secret-tool: {secret_tool} · kwallet: {} · keyring: {keyring_state}\n  \
                 db: {} (profile {}, {}-packed, {}, cookie schema v{}, {matching_encrypted} encrypted cookie(s) for this site)\n  \
                 note: the KWallet folder is per product — looked in {}",
                candidate_keys.len(),
                paths.display,
                if kwallet_bins.is_empty() {
                    "no client found (install kwallet / libsecret)".to_string()
                } else {
                    kwallet_bins.join(", ")
                },
                paths.cookies_db.display(),
                if paths.profile.is_empty() {
                    "-"
                } else {
                    &paths.profile
                },
                paths.origin,
                std::fs::metadata(&paths.cookies_db)
                    .map(|m| m.len())
                    .unwrap_or(0),
                meta_version.map_or("unknown".to_string(), |v| v.to_string()),
                paths.kwallet_folders.join(", "),
            );
            // Schema 24+ binds each value to its domain, so when the keys exist
            // but nothing decrypts, the keyring entry is the thing to check —
            // saying so is more useful than restating that decryption failed.
            #[cfg(not(windows))]
            if has_domain_hash && candidate_keys.len() > 1 {
                tracing::debug!(
                    meta_version,
                    keys = candidate_keys.len(),
                    "schema 24+ domain-bound cookies present; expected the keyring entry"
                );
            }
            // An unreachable keyring needs different advice from a locked one:
            // exporting a D-Bus variable cannot help when the socket lives in
            // another namespace, so the keyring-free path is offered first.
            #[cfg(not(windows))]
            if bus.is_none() && needs_keyring {
                return Err(keyring_unreachable_error(paths.display));
            }
            #[cfg(windows)]
            {
                let decrypt_err = if let Some(key) = &win_key {
                    if let Some((blob, _host)) = &first_blob {
                        match key.decrypt_cookie(blob) {
                            Ok(_) => "key recovered but plaintext did not match (domain hash?)"
                                .to_string(),
                            Err(e) => format!("key recovered but cookie decrypt failed: {e}"),
                        }
                    } else {
                        "no encrypted cookie sample collected".to_string()
                    }
                } else {
                    "key recovery returned no key (see DPAPI error above)".to_string()
                };
                return Err(format!(
                    "no cookies could be decrypted for {}\n  \
                     {tried}\n  \
                     DPAPI/AES-GCM: {decrypt_err}\n  \
                     help: if the browser is Chrome/Brave 127+, cookies use app-bound encryption and\n  \
                     cannot be decrypted externally — import manually (Get cookies.txt LOCALLY -> Export)\n  \
                     or use Firefox; otherwise verify the profile belongs to the same Windows user\n  \
                     and that Local State contains os_crypt.encrypted_key",
                    domains.join(", "),
                ));
            }
            #[cfg(not(windows))]
            return Err(format!(
                "no cookies could be decrypted for {} — {tried}\n  \
                 help: make sure the browser has been opened at least once, and that its \
                 safe-storage key exists and is unlocked (GNOME: 'Passwords and Keys'; \
                 KDE: 'KWallet' — the entry must read '{}' inside the '{}' folder)\n  \
                 help: or import manually, which needs no keyring at all: install \
                 \"Get cookies.txt LOCALLY\" in the browser → Export → \
                 Configuration → Cookie profiles → Import → From file",
                domains.join(", "),
                paths.kwallet_key,
                paths.kwallet_folders.first().copied().unwrap_or("-"),
            ));
        }

        let count = cookies.len();
        let content = to_netscape_with_source(&cookies, browser, sites);
        let path = save_profile(profile_name, &content)?;
        Ok((path, count))
    })();

    // tmp lives inside tmp_dir, which is dropped here and cleans up (incl.
    // any -wal/-shm sidecars).
    let _ = tmp_dir;
    result
}

