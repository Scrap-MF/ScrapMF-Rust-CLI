//! D-Bus/keyring discovery helpers for Chromium cookie decryption.

/// Pure: the inputs are passed in rather than read from the environment, so
/// this is testable without mutating process state (which needs `unsafe` on
/// Rust 2024, and this crate forbids unsafe).
pub(super) fn resolve_dbus_address_in(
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
pub(super) fn current_uid() -> Option<u32> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| {
        let rest = line.strip_prefix("Uid:")?;
        rest.split_whitespace().next()?.parse().ok()
    })
}

/// The D-Bus session bus address, if one is reachable from this process.
pub(super) fn resolve_dbus_address() -> Option<String> {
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
pub(super) fn keyring_outside_namespace() -> bool {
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
pub(super) fn keyring_unreachable_error(display: &str) -> String {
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
    format!(
        "{cause}\n  \
         help: skip the keyring entirely — in {display} install \"Get cookies.txt LOCALLY\", \
         log in, Export, then Configuration → Cookie profiles → Import → From file\n  \
         help: outside a chroot, run scrapmf from your desktop session, or set \
         DBUS_SESSION_BUS_ADDRESS=\"unix:path=/run/user/$UID/bus\" (uid from 'id -u')\n  \
         note: this is an environment problem, not a scrapmf bug; libsecret and KWallet \
         are both D-Bus clients"
    )
}

/// KWallet client binaries, newest generation first. `kwallet-query` is the
/// legacy KDE 4 tool and is absent on a modern Plasma 6 install, which ships
/// `kwalletctl6`; the legacy name is kept last so old systems still work.
pub(super) const KWALLET_BINARIES: &[&str] = crate::browsers::KWALLET_CLIENTS;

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
pub(super) fn kwallet_candidate_passwords(folders: &[&str], entry: &str) -> Vec<String> {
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
                let Ok(output) = crate::process::Executor::capture_with_policy(
                    &mut cmd,
                    crate::process::ProcessLimits::probe(),
                ) else {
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
