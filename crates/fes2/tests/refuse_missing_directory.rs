//! `-C` naming something that is not a directory is refused before any library, cache or daemon is
//! used, and `lint` fails when it could not read any KB in its scope.
#![allow(clippy::unwrap_used)]

use crate::common;

use common::Fes;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// A KB to run from (`here`), and a user config whose default library holds another KB (`main`).
/// Either is what a missing `-C` directory used to fall back to.
struct Fixture {
    tmp: TempDir,
    here: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let here = tmp.path().join("here");
        for name in ["here", "main"] {
            let kb = tmp.path().join(name);
            std::fs::create_dir_all(kb.join("notes")).unwrap();
            std::fs::write(
                kb.join("kb.yaml"),
                format!("version: 2\nname: {name}\ntypes:\n  note:\n    fields: {{}}\n"),
            )
            .unwrap();
            std::fs::write(
                kb.join(format!("notes/{name}-1.md")),
                format!("---\nid: {name}-1\ntitle: Secret of {name}\ntype: note\n---\n\nBody.\n"),
            )
            .unwrap();
        }
        let fx = Self { tmp, here };
        fx.write_config(&["main"]);
        fx
    }

    /// Makes the default library hold one KB per folder name.
    fn write_config(&self, folders: &[&str]) {
        let mut text = "default_library = \"lib\"\n[libraries.lib]\n".to_owned();
        for name in folders {
            let dir = self.tmp.path().join(name);
            text.push_str(&format!("{name} = '{}'\n", dir.display()));
        }
        std::fs::write(self.tmp.path().join("config.toml"), text).unwrap();
    }

    fn fes(&self, args: &[&str]) -> Fes {
        Fes::bin(env!("CARGO_BIN_EXE_fes"))
            .cache(self.tmp.path().join("cache"))
            .env("FES2_CONFIG", self.tmp.path().join("config.toml"))
            .env("FES2_NO_DAEMON", "1")
            .env("FES2_FORMAT", "json")
            .current_dir(&self.here)
            .args(args)
    }

    /// Every path under the fixture, cache included.
    fn tree(&self) -> BTreeSet<PathBuf> {
        fn walk(dir: &Path, out: &mut BTreeSet<PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                }
                out.insert(path);
            }
        }
        let mut out = BTreeSet::new();
        walk(self.tmp.path(), &mut out);
        out
    }

    /// Runs `fes -C <dir> <args>` and checks that it refused `dir` and touched nothing.
    fn assert_refused(&self, dir: &str, args: &[&str], problem: &str) {
        let before = self.tree();
        let (code, stdout, stderr) = self.fes(&["-C", dir]).args(args).text();
        let ctx = format!("-C {dir} {args:?}\nstdout: {stdout}\nstderr: {stderr}");
        assert_eq!(code, 2, "{ctx}");
        assert_eq!(stdout, "", "{ctx}");
        let err: Value = serde_json::from_str(&stderr).unwrap();
        assert_eq!(err["error"]["code"], "INVALID_ARGUMENT", "{ctx}");
        let message = err["error"]["message"].as_str().unwrap();
        assert!(message.contains(&format!("'{dir}' {problem}")), "{ctx}");
        assert!(err["error"]["suggestion"].is_string(), "{ctx}");
        assert_eq!(self.tree(), before, "{ctx}");
    }
}

const LINT: &[&str] = &["lint"];
const QUERY: &[&str] = &["query", "Secret"];
const CREATE: &[&str] = &["create", "-t", "note", "--id", "stray", "--title", "Stray"];

#[test]
fn a_bare_missing_name_is_refused() {
    let fx = Fixture::new();
    for args in [LINT, QUERY, CREATE] {
        fx.assert_refused("nope", args, "does not exist");
    }
}

#[test]
fn a_missing_relative_path_does_not_fall_back_to_the_kb_around_it() {
    let fx = Fixture::new();
    for args in [LINT, QUERY, CREATE] {
        fx.assert_refused("./nope", args, "does not exist");
    }
}

#[test]
fn a_missing_absolute_path_does_not_fall_back_to_the_default_library() {
    let fx = Fixture::new();
    let missing = fx.tmp.path().join("missing").join("path");
    for args in [LINT, QUERY, CREATE] {
        fx.assert_refused(missing.to_str().unwrap(), args, "does not exist");
    }
}

#[test]
fn a_file_is_refused_even_by_commands_that_create_a_directory() {
    let fx = Fixture::new();
    for args in [LINT, QUERY, CREATE, &["init"]] {
        fx.assert_refused("kb.yaml", args, "is not a directory");
    }
}

/// Commands that resolve their directory without the engine, or start a server on it.
#[test]
fn servers_and_setup_commands_refuse_the_same_way() {
    let fx = Fixture::new();
    for args in [
        &["mcp"][..],
        // The bind address is invalid so that a build without the check fails instead of serving.
        &["serve", "--bind", "not-an-address"],
        &["batch"],
        &["status"],
        &["pulse"],
        &["adopt"],
        &["library", "which"],
        &["mcp-setup", "--project"],
        &["feedback", "--slug", "s", "--friction", "f"],
        &["__complete", "ids"],
    ] {
        fx.assert_refused("./nope", args, "does not exist");
    }
}

/// A listener stands in for the daemon and counts connections, so that a check made only after
/// trying the daemon would show up.
#[cfg(unix)]
#[test]
fn a_missing_directory_is_refused_before_a_daemon_is_contacted() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let fx = Fixture::new();
    let sock = fx.tmp.path().join("d.sock");
    let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    let connections = std::sync::Arc::new(AtomicUsize::new(0));
    let seen = std::sync::Arc::clone(&connections);
    std::thread::spawn(move || {
        while let Ok((stream, _)) = listener.accept() {
            seen.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    let run = |dir: &str| {
        fx.fes(&["-C", dir, "lint"])
            .env_remove("FES2_NO_DAEMON")
            .env("FES2_DAEMON_SOCKET", &sock)
            .json()
    };

    // The same command on a real directory does connect.
    run(".");
    assert_eq!(connections.load(Ordering::SeqCst), 1);

    let (code, val, _) = run("./nope");
    assert_eq!(code, 2, "{val}");
    assert_eq!(val["error"]["code"], "INVALID_ARGUMENT");
    assert_eq!(connections.load(Ordering::SeqCst), 1);
}

#[test]
fn init_and_demo_still_create_their_target_below_a_missing_directory() {
    let fx = Fixture::new();
    for args in [&["init", "sub"][..], &["demo", "--dir", "sub"]] {
        let dir = format!("new-{}", args[0]);
        let (code, _, stderr) = fx.fes(&["-C", &dir]).args(args).text();
        assert_eq!(code, 0, "{args:?}: {stderr}");
        assert!(fx.here.join(dir).join("sub/kb.yaml").is_file(), "{args:?}");
    }
}

#[test]
fn an_existing_directory_without_a_kb_still_uses_the_default_library() {
    let fx = Fixture::new();
    let empty = fx.tmp.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let (code, val, stderr) = fx.fes(&["-C", empty.to_str().unwrap(), "lint"]).json();
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(val["library"], "lib");
    assert_eq!(val["checked_entries"], 1);
}

#[test]
fn lint_fails_when_no_kb_in_scope_could_be_read() {
    let fx = Fixture::new();
    fx.write_config(&["gone", "lost"]);
    let root = fx.tmp.path().to_str().unwrap();

    let (code, stdout, stderr) = fx.fes(&["-C", root, "lint"]).text();
    assert_ne!(code, 0, "{stdout}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["checked_entries"], 0);
    assert_eq!(report["unreadable_kbs"].as_array().unwrap().len(), 2);
    let err: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(
        err["error"]["code"],
        report["unreadable_kbs"][0]["error_code"]
    );
    assert!(err["error"]["message"].as_str().unwrap().contains("'gone'"));

    // Naming one of the KBs fails with the same code.
    let (named_code, named, _) = fx.fes(&["-C", root, "lint", "--kb", "gone"]).json();
    assert_eq!(named_code, code);
    assert_eq!(named["error"]["code"], err["error"]["code"]);

    let (batch_code, line, _) = fx
        .fes(&["-C", root, "batch"])
        .stdin(Some("[\"lint\"]\n"))
        .json();
    assert_eq!(batch_code, code, "{line}");
    assert_eq!(line["result"]["checked_entries"], 0);
}

#[test]
fn lint_with_some_kbs_readable_is_unchanged() {
    let fx = Fixture::new();
    fx.write_config(&["gone", "main"]);
    let (code, stdout, stderr) = fx
        .fes(&["-C", fx.tmp.path().to_str().unwrap(), "lint"])
        .text();
    assert_eq!((code, stderr.as_str()), (0, ""), "{stdout}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["checked_entries"], 1);
    assert_eq!(report["unreadable_kbs"].as_array().unwrap().len(), 1);
}

#[cfg(unix)]
mod locked {
    //! Directories that permissions hide, next to and inside the KB `here`. Those inside have a
    //! dotted name, because `here` skips them: a locked folder it does not skip makes the whole KB
    //! unreadable, which would hide a fallback to it.

    use super::{Fixture, CREATE, LINT, QUERY};
    use fes2::daemon::{start_daemon, DaemonConfig};
    use serde_json::{json, Value};
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::path::{Path, PathBuf};

    /// Locks a directory until dropped, so that the fixture can be removed.
    struct Locked(PathBuf);

    impl Locked {
        /// `None` as root, who may read it anyway.
        fn new(dir: PathBuf) -> Option<Self> {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
            let locked = Self(dir);
            std::fs::read_dir(&locked.0).is_err().then_some(locked)
        }
    }

    impl Drop for Locked {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }

    fn notes(fx: &Fixture) -> usize {
        std::fs::read_dir(fx.here.join("notes")).unwrap().count()
    }

    /// Runs a read and a write on the locked directory `dir`: both must fail or find nothing, and
    /// neither may involve the KB `here`.
    fn assert_here_untouched(fx: &Fixture, dir: &str) {
        for args in [LINT, QUERY, CREATE] {
            let (code, stdout, stderr) = fx.fes(&["-C", dir]).args(args).text();
            let ctx = format!("-C {dir} {args:?}\nstdout: {stdout}\nstderr: {stderr}");
            assert!(!stdout.contains("here-1"), "{ctx}");
            if args != QUERY {
                assert_eq!(code, 1, "{ctx}");
                assert!(stderr.contains("PERMISSION_DENIED"), "{ctx}");
            }
            if args != CREATE {
                let report: Value = serde_json::from_str(&stdout).unwrap();
                assert_eq!(report["unreadable_kbs"][0]["kb"], "locked", "{ctx}");
            }
            assert_eq!(notes(fx), 1, "{ctx}");
        }
    }

    #[test]
    fn a_path_below_a_locked_directory_is_refused() {
        let fx = Fixture::new();
        std::fs::create_dir_all(fx.tmp.path().join("priv/kb")).unwrap();
        symlink("../priv/kb", fx.here.join("lnk")).unwrap();
        let (Some(_outside), Some(_inside)) = (
            Locked::new(fx.tmp.path().join("priv")),
            Locked::new(fx.here.join(".priv")),
        ) else {
            return;
        };
        for dir in ["./lnk", "./.priv/missing", "../priv/missing"] {
            for args in [LINT, QUERY, CREATE, &["mcp"], &["init", "sub"]] {
                let (code, stdout, stderr) = fx.fes(&["-C", dir]).args(args).text();
                let ctx = format!("-C {dir} {args:?}\nstdout: {stdout}\nstderr: {stderr}");
                assert_eq!((code, stdout.as_str()), (2, ""), "{ctx}");
                let err: Value = serde_json::from_str(&stderr).unwrap();
                assert_eq!(err["error"]["code"], "INVALID_ARGUMENT", "{ctx}");
                let message = err["error"]["message"].as_str().unwrap();
                assert!(
                    message.contains(&format!("'{dir}' cannot be inspected")),
                    "{ctx}"
                );
                assert!(message.contains("ermission denied"), "{ctx}");
                assert_eq!(notes(&fx), 1, "{ctx}");
            }
        }
    }

    #[test]
    fn a_locked_directory_is_not_taken_for_part_of_the_kb_around_it() {
        let fx = Fixture::new();
        let Some(_locked) = Locked::new(fx.here.join(".locked")) else {
            return;
        };
        symlink(".locked", fx.here.join("lnk")).unwrap();
        for dir in ["./.locked", "./lnk"] {
            assert_here_untouched(&fx, dir);
        }
        // Nor when the default library lists the KB around it, alone or with the locked one.
        fx.write_config(&["here"]);
        assert_here_untouched(&fx, "./.locked");
        let (_, which, _) = fx.fes(&["-C", "./.locked", "library", "which"]).json();
        assert_eq!(which["kbs"].as_array().unwrap().len(), 1, "{which}");
        assert_eq!(which["kbs"][0]["kb"], "locked", "{which}");
        let config = format!(
            "default_library = \"lib\"\n[libraries.lib]\nhere = '{0}'\nlocked = '{0}/.locked'\n",
            fx.here.display()
        );
        std::fs::write(fx.tmp.path().join("config.toml"), config).unwrap();
        assert_here_untouched(&fx, "./.locked");
        // Nor when a local library file does.
        std::fs::write(
            fx.here.join(".fes2-library.toml"),
            "library = \"local\"\n[kbs]\nhere = \".\"\n",
        )
        .unwrap();
        assert_here_untouched(&fx, "./.locked");
    }

    #[test]
    fn a_locked_kb_keeps_the_report_of_the_library_that_lists_it() {
        let fx = Fixture::new();
        let Some(_locked) = Locked::new(fx.tmp.path().join("locked")) else {
            return;
        };
        fx.write_config(&["main", "locked"]);
        let (code, report, _) = fx.fes(&["-C", "../locked", "lint"]).json();
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["library"], "lib");
        assert_eq!(report["checked_entries"], 1);
        assert_eq!(report["unreadable_kbs"][0]["kb"], "locked");
    }

    #[test]
    fn a_daemon_on_the_kb_around_it_does_not_answer_for_a_locked_directory() {
        let fx = Fixture::new();
        let Some(_locked) = Locked::new(fx.here.join(".locked")) else {
            return;
        };
        let sock = fx.tmp.path().join("d.sock");
        let _daemon = start_daemon(DaemonConfig {
            cwd: fx.here.clone(),
            cache_dir: Some(fx.tmp.path().join("daemon-cache")),
            bind: "127.0.0.1:0".into(),
            socket: Some(sock.clone()),
            token_file: Some(fx.tmp.path().join("serve.token")),
            sync_interval_ms: 500,
            authorizer: None,
        })
        .unwrap();
        let ask = |cwd: &Path| {
            use std::io::{BufRead, BufReader, Write};
            let mut stream = std::os::unix::net::UnixStream::connect(&sock).unwrap();
            let request = json!({"cwd": cwd, "request": {"op": "query", "params": {}}});
            writeln!(stream, "{request}").unwrap();
            let mut line = String::new();
            BufReader::new(stream).read_line(&mut line).unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        };
        let served = ask(&fx.here);
        assert_eq!(served["ok"], true, "{served}");
        assert_eq!(ask(&fx.here.join(".locked"))["library_mismatch"], true);

        let (code, val, _) = fx
            .fes(&["-C", "./.locked"])
            .args(CREATE)
            .env_remove("FES2_NO_DAEMON")
            .env("FES2_DAEMON_SOCKET", &sock)
            .json();
        assert_eq!(code, 1, "{val}");
        assert_eq!(val["error"]["code"], "PERMISSION_DENIED");
        assert_eq!(notes(&fx), 1);
    }

    /// A project whose `kb` folder is locked: `-C proj` means that KB, as when it can be read.
    fn project_with_locked_kb(fx: &Fixture) -> Option<(PathBuf, Locked)> {
        let proj = fx.tmp.path().join("proj");
        let locked = Locked::new(proj.join("kb"))?;
        Some((proj, locked))
    }

    #[test]
    fn a_locked_kb_subfolder_does_not_fall_back_to_the_default_library() {
        let fx = Fixture::new();
        let Some((proj, _locked)) = project_with_locked_kb(&fx) else {
            return;
        };
        let main = fx.tmp.path().join("main");
        let entry = main.join("notes/main-1.md");
        let bytes = std::fs::read(&entry).unwrap();
        for args in [
            LINT,
            QUERY,
            CREATE,
            &["get", "main-1"],
            &["patch", "main-1", "--set", "title=Changed"],
            &["delete", "main-1"],
            &["orient"],
            &["schema"],
            &["health"],
            &["status"],
            &["pulse"],
            &["queue", "ready"],
            &["sync"],
            &["__complete", "ids"],
        ] {
            let from_proj = fx.fes(args).current_dir(&proj);
            for cmd in [fx.fes(&["-C", "../proj"]).args(args), from_proj] {
                let (_, stdout, stderr) = cmd.text();
                let ctx = format!("{args:?}\nstdout: {stdout}\nstderr: {stderr}");
                assert!(!stdout.contains("Secret of main"), "{ctx}");
                assert!(!stdout.contains("\"lib\""), "{ctx}");
                assert!(!stdout.contains("main-1"), "{ctx}");
                assert_eq!(std::fs::read(&entry).unwrap(), bytes, "{ctx}");
                assert_eq!(
                    std::fs::read_dir(main.join("notes")).unwrap().count(),
                    1,
                    "{ctx}"
                );
            }
        }
        for args in [LINT, CREATE] {
            let (code, _, stderr) = fx.fes(&["-C", "../proj"]).args(args).text();
            assert_eq!(code, 1, "{args:?}: {stderr}");
            assert!(stderr.contains("PERMISSION_DENIED"), "{args:?}: {stderr}");
        }
        let (_, report, _) = fx.fes(&["-C", "../proj"]).args(QUERY).json();
        assert_eq!(report["unreadable_kbs"][0]["kb"], "kb", "{report}");
        let (_, which, _) = fx.fes(&["-C", "../proj", "library", "which"]).json();
        assert_eq!(which["kbs"].as_array().unwrap().len(), 1, "{which}");
        assert_eq!(which["kbs"][0]["kb"], "kb", "{which}");
    }

    #[test]
    fn a_locked_kb_subfolder_keeps_the_library_that_lists_it() {
        let fx = Fixture::new();
        let Some((_, _locked)) = project_with_locked_kb(&fx) else {
            return;
        };
        fx.write_config(&["main", "proj/kb"]);
        let config = fx.tmp.path().join("config.toml");
        let text = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, text.replace("proj/kb = ", "mine = ")).unwrap();
        let (code, report, _) = fx.fes(&["-C", "../proj", "lint"]).json();
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["library"], "lib");
        assert_eq!(report["unreadable_kbs"][0]["kb"], "mine");
        // The write names no KB, and the locked one may be the one meant.
        let (code, val, _) = fx.fes(&["-C", "../proj"]).args(CREATE).json();
        assert_eq!(code, 2, "{val}");
        assert_eq!(val["error"]["code"], "INVALID_ARGUMENT", "{val}");
    }

    /// Mode 111 shows that there is no `kb.yaml`, but not whether there are notes, which are enough
    /// to make the project a KB when it is named with `-C`.
    #[test]
    fn a_kb_subfolder_that_cannot_be_listed_does_not_fall_back_either() {
        let fx = Fixture::new();
        let Some((proj, locked)) = project_with_locked_kb(&fx) else {
            return;
        };
        std::fs::set_permissions(&locked.0, std::fs::Permissions::from_mode(0o111)).unwrap();
        for args in [LINT, CREATE] {
            let (code, stdout, stderr) = fx.fes(&["-C", "../proj"]).args(args).text();
            let ctx = format!("{args:?}\nstdout: {stdout}\nstderr: {stderr}");
            assert_eq!(code, 1, "{ctx}");
            assert!(stderr.contains("PERMISSION_DENIED"), "{ctx}");
        }
        let main_notes = std::fs::read_dir(fx.tmp.path().join("main/notes")).unwrap();
        assert_eq!(main_notes.count(), 1);
        let (_, which, _) = fx.fes(&["-C", "../proj", "library", "which"]).json();
        assert_eq!(which["kbs"][0]["kb"], "kb", "{which}");
        // Without `-C`, a `kb` folder that has no `kb.yaml` never counted.
        let (code, report, _) = fx.fes(LINT).current_dir(&proj).json();
        assert_eq!((code, &report["library"]), (0, &Value::from("lib")));
    }

    /// Mode 444 lists names but opens nothing, so it still shows whether there is a `kb.yaml`.
    #[test]
    fn a_kb_subfolder_seen_to_hold_no_kb_yaml_does_not_hide_the_notes_beside_it() {
        let fx = Fixture::new();
        let kb = fx.tmp.path().join("proj/kb");
        std::fs::create_dir_all(&kb).unwrap();
        std::fs::write(kb.join("a.md"), "A.\n").unwrap();
        let Some((proj, locked)) = project_with_locked_kb(&fx) else {
            return;
        };
        std::fs::set_permissions(&locked.0, std::fs::Permissions::from_mode(0o444)).unwrap();
        // Alone, its notes may be the KB that was meant.
        let (code, val, _) = fx.fes(&["-C", "../proj"]).args(CREATE).json();
        assert_eq!(code, 1, "{val}");
        assert_eq!(val["error"]["code"], "PERMISSION_DENIED", "{val}");

        let note = "---\nid: own\ntitle: Own\ntype: note\n---\n\nBody.\n";
        std::fs::write(proj.join("own.md"), note).unwrap();
        let (_, which, _) = fx.fes(&["-C", "../proj", "library", "which"]).json();
        assert_eq!(which["kbs"][0]["kb"], "proj", "{which}");
        // A file in there that cannot be opened makes all of `proj` unreadable, so read it without.
        std::fs::set_permissions(&kb, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_file(kb.join("a.md")).unwrap();
        std::fs::set_permissions(&kb, std::fs::Permissions::from_mode(0o444)).unwrap();
        let (code, val, stderr) = fx.fes(&["-C", "../proj", "get", "own"]).json();
        assert_eq!(code, 0, "{val} {stderr}");
        assert_eq!(val["id"], "own");
    }

    #[test]
    fn library_which_agrees_when_a_library_file_beside_a_locked_kb_is_malformed() {
        let fx = Fixture::new();
        let kb = fx.tmp.path().join("proj/kb");
        std::fs::create_dir_all(&kb).unwrap();
        std::fs::write(kb.join(".fes2-library.toml"), "not = [").unwrap();
        let Some((_, locked)) = project_with_locked_kb(&fx) else {
            return;
        };
        std::fs::set_permissions(&locked.0, std::fs::Permissions::from_mode(0o111)).unwrap();
        let (_, report, _) = fx.fes(&["-C", "../proj"]).args(QUERY).json();
        assert_eq!(report["library"], "local-kb", "{report}");
        let (_, which, _) = fx.fes(&["-C", "../proj", "library", "which"]).json();
        assert_eq!(which["library_name"], "local-kb", "{which}");
    }
}
