#![cfg(target_os = "linux")]
#![allow(clippy::expect_used)]
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn desktop_hang_does_not_delay_another_cycle_or_hide_source_errors() {
    let tmp = tempfile::tempdir().expect("temp");
    let root = tmp.path();
    let cfg = root.join("scrapmf");
    fs::create_dir_all(cfg.join("tasks")).expect("tasks");
    fs::write(
        cfg.join("config.toml"),
        "[general]\nwatch_max_concurrent=1\n",
    )
    .expect("config");
    let mock = root.join("gallery-dl");
    let python = root.join("python3");
    let notify = root.join("notify-send");
    fs::write(
        &mock,
        format!("#!{}\nfrom gallery_dl import main\n", python.display()),
    )
    .expect("entry");
    fs::write(&python, "#!/bin/sh\ntouch downloaded\n").expect("provider");
    fs::write(
        &notify,
        r#"#!/bin/sh
i=0
while [ ! -e downloaded ] && [ "$i" -lt 100 ]; do
    sleep 0.01
    i=$((i+1))
done
if [ -e downloaded ]; then touch delivered-in-parallel; fi
sleep 5
touch too-late
"#,
    )
    .expect("notifier");
    for path in [&mock, &python, &notify] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("mode");
    }
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_scrapmf"))
            .current_dir(root)
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root)
            .env("XDG_DATA_HOME", root)
            .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
            .env("SCRAPMF_NO_INIT", "1")
            .env("SCRAPMF_GALLERY_DL", &mock)
            .arg("watch")
            .args(args)
            .output()
            .expect("watch")
    };
    for name in ["missing", "saved", "broken"] {
        fs::write(
            cfg.join(format!("tasks/{name}.toml")),
            "[[accounts.instagram]]\nusername='demo'\nkinds=['Posts']",
        )
        .expect("task");
    }
    assert!(
        run(&["add", "a", "task:missing", "--notify"])
            .status
            .success()
    );
    assert!(run(&["add", "b", "task:saved"]).status.success());
    assert!(run(&["add", "c", "task:broken"]).status.success());
    fs::remove_file(cfg.join("tasks/missing.toml")).expect("remove");
    fs::write(cfg.join("tasks/broken.toml"), "private-marker = [").expect("invalid");
    let result = run(&["run", "--once"]);
    assert!(!result.status.success());
    assert!(root.join("delivered-in-parallel").exists(), "{result:?}");
    assert!(!root.join("too-late").exists());
    let history = String::from_utf8(run(&["history"]).stdout).expect("history");
    assert!(
        history.contains("a  error") && history.contains("task unavailable"),
        "{history}"
    );
    assert!(
        history.contains("b  ok") && history.contains("invalid task configuration"),
        "{history}"
    );
    assert!(!history.contains("private-marker"));
}

#[test]
fn once_drains_bounded_batches_and_rejects_opaque_backends() {
    let tmp = tempfile::tempdir().expect("temp");
    let root = tmp.path();
    let cfg = root.join("scrapmf");
    fs::create_dir_all(cfg.join("tasks")).expect("tasks");
    fs::write(
        cfg.join("config.toml"),
        "[general]\nwatch_max_concurrent=1\nsession_interval_seconds=0",
    )
    .expect("config");
    let binary = root.join("gallery-dl");
    let python = root.join("python3");
    fs::write(
        &binary,
        format!("#!{}\nfrom gallery_dl import main\n", python.display()),
    )
    .expect("entry");
    fs::write(
        &python,
        r#"#!/bin/sh
mkdir occupied || exit 1
echo started >> calls
sleep 0.1
rmdir occupied
"#,
    )
    .expect("mock");
    for path in [&binary, &python] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("mode");
    }
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_scrapmf"))
            .current_dir(root)
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root)
            .env("XDG_DATA_HOME", root)
            .env("SCRAPMF_NO_INIT", "1")
            .env("SCRAPMF_GALLERY_DL", &binary)
            .arg("watch")
            .args(args)
            .output()
            .expect("watch")
    };
    for (name, site, kinds) in [
        ("a", "instagram", "Posts"),
        ("b", "twitter", "Media"),
        ("c", "instagram", "Posts"),
    ] {
        fs::write(
            cfg.join(format!("tasks/{name}.toml")),
            format!("[[accounts.{site}]]\nusername='{name}test'\nkinds=['{kinds}']"),
        )
        .expect("task");
        assert!(
            run(&["add", name, &format!("task:{name}")])
                .status
                .success()
        );
    }
    let result = run(&["run", "--once"]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(String::from_utf8_lossy(&result.stdout).lines().count(), 3);
    assert_eq!(
        fs::read_to_string(root.join("calls"))
            .expect("calls")
            .lines()
            .count(),
        4
    );
    fs::write(&binary, "#!/bin/sh\ntouch unsafe\n").expect("opaque");
    assert!(run(&["add", "d", "task:a"]).status.success());
    let result = run(&["run", "--once"]);
    assert!(!result.status.success());
    assert!(!root.join("unsafe").exists());
    assert!(String::from_utf8_lossy(&result.stdout).contains("requires guarded gallery-dl"));
}

#[test]
fn independent_cycles_reload_sources_and_keep_their_own_history() {
    let tmp = tempfile::tempdir().expect("temp");
    let root = tmp.path();
    let cfg = root.join("scrapmf");
    let mock = root.join("gallery-dl");
    let python = root.join("python3");
    fs::write(
        &mock,
        format!("#!{}\nfrom gallery_dl import main\n", python.display()),
    )
    .expect("entrypoint");
    fs::set_permissions(&mock, fs::Permissions::from_mode(0o700)).expect("chmod");
    fs::write(
        &python,
        r#"#!/bin/sh
[ "$1" = "-I" ] && [ "$2" = "-c" ] || exit 2
shift 3
echo "$@" >> calls
case "$*" in
    *alice*) touch a; other=b ;;
    *bob*) touch b; other=a ;;
    *) touch new.jpg skipped.jpg; echo new.jpg; echo new.jpg; echo '# skipped.jpg'; exit 0 ;;
esac
i=0
while [ ! -e "$other" ]; do
    i=$((i+1))
    [ "$i" -lt 100 ] || exit 1
    sleep 0.05
done
"#,
    )
    .expect("mock");
    fs::set_permissions(&python, fs::Permissions::from_mode(0o700)).expect("chmod");
    for (folder, site, user) in [
        ("tasks", "instagram", "alice"),
        ("profiles", "twitter", "bob"),
        ("watch", "instagram", "carol"),
    ] {
        fs::create_dir_all(cfg.join(folder)).expect("mkdir");
        let kinds = if folder == "profiles" {
            ""
        } else {
            "kinds = ['Posts']"
        };
        fs::write(
            cfg.join(folder).join("saved.toml"),
            format!("[[accounts.{site}]]\nusername='{user}'\n{kinds}\n"),
        )
        .expect("source");
    }
    fs::write(
        cfg.join("config.toml"),
        "[general]\nsession_interval_seconds=0\n",
    )
    .expect("config");
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_scrapmf"))
            .current_dir(root)
            .env("XDG_CONFIG_HOME", root)
            .env("XDG_DATA_HOME", root)
            .env("HOME", root)
            .env("SCRAPMF_GALLERY_DL", &mock)
            .env("SCRAPMF_NO_INIT", "1")
            .arg("watch")
            .args(args)
            .output()
            .expect("run");
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("utf8")
    };
    run(&["add", "one", "task:saved", "--every", "120"]);
    run(&["add", "two", "profile:saved", "--kinds", "Media"]);
    run(&["add", "three", "custom:saved"]);
    run(&["pause", "three"]);
    run(&["edit", "three", "--every", "7200", "--notify", "false"]);
    assert!(run(&["list"]).contains("7200s  paused"));
    run(&["run", "--once"]);
    let history = run(&["history"]);
    assert_eq!(history.lines().count(), 2);
    assert!(!history.contains("three"));
    run(&["run", "--once"]);
    assert_eq!(run(&["history"]), history);
    fs::write(
        cfg.join("watch/saved.toml"),
        "[[accounts.instagram]]\nusername='dave'\nkinds=['Posts']",
    )
    .expect("change");
    run(&["resume", "three"]);
    run(&["run", "--once"]);
    let calls = fs::read_to_string(root.join("calls")).expect("calls");
    assert!(calls.contains("dave") && !calls.contains("carol"));
    assert!(run(&["history", "three"]).contains("files=1"));
    assert!(run(&["list"]).contains("UTC  last:"));
    assert_eq!(run(&["prune", "--days", "30"]).trim(), "0");
    run(&["remove", "three"]);
    assert!(!run(&["list"]).contains("three"));
    assert!(run(&["history", "three"]).contains("three  ok"));
    run(&["add", "three", "custom:saved"]);
    assert!(run(&["history", "three"]).is_empty());
    assert!(
        run(&["list"])
            .lines()
            .any(|line| line.starts_with("three ") && line.ends_with("last: -"))
    );
    assert!(run(&["history", "three", "--archived"]).contains("three  ok"));
    run(&["run", "--once"]);
    let new = run(&["history", "three"]);
    let previous = run(&["history", "three", "--archived"]);
    assert_eq!(new.lines().count(), 1);
    assert_eq!(previous.lines().count(), 1);
    assert_ne!(new.split("[#").last(), previous.split("[#").last());
}

#[test]
fn migration_preserves_legacy_history_and_retention_is_opt_in() {
    let tmp = tempfile::tempdir().expect("temp");
    let root = tmp.path();
    let cfg = root.join("scrapmf");
    let watch = cfg.join("watch");
    fs::create_dir_all(&watch).expect("watch");
    fs::write(cfg.join("config.toml"), "[general]\n").expect("config");
    let db = rusqlite::Connection::open(watch.join("watch.sqlite")).expect("database");
    db.execute_batch(
        "CREATE TABLE monitors(name TEXT PRIMARY KEY,source TEXT,kinds TEXT,interval_s INTEGER,
            notify INTEGER,enabled INTEGER,due INTEGER,started INTEGER);
         CREATE TABLE history(name TEXT,started INTEGER,finished INTEGER,status TEXT,
            completed INTEGER,failed INTEGER,files INTEGER,reason TEXT);
         CREATE INDEX history_name ON history(name,finished);
         INSERT INTO monitors VALUES ('Favorites','task:old','',120,3,0,0,100);
         INSERT INTO history VALUES ('Favorites',1,2,'ok',1,0,42,'');
         PRAGMA user_version=1;",
    )
    .expect("legacy schema");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_scrapmf"))
            .current_dir(root)
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root)
            .env("XDG_DATA_HOME", root)
            .env("SCRAPMF_NO_INIT", "1")
            .arg("watch")
            .args(args)
            .output()
            .expect("watch")
    };
    let lock = fs::File::create(watch.join("scheduler.lock")).expect("lock");
    fs2::FileExt::try_lock_exclusive(&lock).expect("simulate active service");
    assert!(!run(&["list"]).status.success());
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .expect("version"),
        1
    );
    drop(lock);
    let list = run(&["list"]);
    assert!(list.status.success(), "{list:?}");
    assert!(String::from_utf8_lossy(&list.stdout).contains("120s  paused  last: -"));
    assert!(run(&["history", "Favorites"]).stdout.is_empty());
    assert!(run(&["run", "--once"]).status.success());
    let archived = run(&["history", "--archived"]);
    let text = String::from_utf8_lossy(&archived.stdout);
    assert!(
        text.contains("files=42") && text.contains("[legacy]"),
        "{text}"
    );
    let active = run(&["history", "Favorites"]);
    assert!(String::from_utf8_lossy(&active.stdout).contains("interrupted"));
    fs::write(
        cfg.join("config.toml"),
        "[general]\nwatch_history_days=30\n",
    )
    .expect("retention");
    assert!(run(&["run", "--once"]).status.success());
    assert!(run(&["history", "--archived"]).stdout.is_empty());
    assert_eq!(run(&["history", "Favorites"]).stdout, active.stdout);
    assert_eq!(
        db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .expect("integrity"),
        "ok"
    );
}

#[test]
fn service_install_is_separate_from_enable_and_protects_custom_units() {
    let tmp = tempfile::tempdir().expect("temp");
    let root = tmp.path();
    let mock = root.join("systemctl");
    fs::write(&mock, "#!/bin/sh\necho \"$@\" >> calls\n").expect("mock");
    fs::set_permissions(&mock, fs::Permissions::from_mode(0o700)).expect("chmod");
    let run = |action: &str| {
        Command::new(env!("CARGO_BIN_EXE_scrapmf"))
            .current_dir(root)
            .env("XDG_CONFIG_HOME", root)
            .env("PATH", root)
            .args(["watch", "service", action])
            .output()
            .expect("run")
            .status
            .success()
    };
    let unit = root.join("systemd/user/scrapmf-watch.service");
    assert!(run("install"));
    assert!(
        fs::read_to_string(&unit)
            .expect("unit")
            .contains(" watch run")
    );
    assert_eq!(
        fs::read_to_string(root.join("calls"))
            .expect("calls")
            .trim(),
        "--user --no-pager daemon-reload"
    );
    assert!(run("enable"));
    assert!(run("disable"));
    assert!(run("uninstall"));
    assert!(!unit.exists());
    let calls = fs::read_to_string(root.join("calls")).expect("calls");
    assert!(calls.contains("enable scrapmf-watch.service"));
    assert!(!calls.contains("enable --now"));
    assert!(calls.contains("disable scrapmf-watch.service"));
    assert!(calls.contains("disable --now scrapmf-watch.service"));
    fs::write(&unit, "custom").expect("custom");
    assert!(!run("install"));
    assert!(!run("uninstall"));
    assert_eq!(fs::read_to_string(unit).expect("unit"), "custom");
}
