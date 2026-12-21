//! `workspace` end to end, without Docker or the real Herdr: a throwaway git
//! repo, a scratch `HOME`, and a fake `herdr-app` first on `PATH` that logs
//! every call. The environment is set on each child process, never on the
//! test process, so the tests can run in parallel.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT: AtomicU32 = AtomicU32::new(0);

struct Fixture {
    base: PathBuf,
    home: PathBuf,
    repo: PathBuf,
    bin: PathBuf,
    log: PathBuf,
}

impl Fixture {
    /// `status` is the exit code of `herdr-app status`; `ls` is what
    /// `herdr-app ls` prints.
    fn new(project: &str, config: &str, status: i32, ls: &str) -> Fixture {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let base = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("wt-workspace-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (home, repo, bin) = (base.join("home"), base.join(project), base.join("bin"));
        for dir in [&home, &repo, &bin] {
            fs::create_dir_all(dir).unwrap();
        }
        let log = base.join("herdr-app.log");

        let script = format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$1\" in\n  do) if [ -d \"$(cat '{when}.watch' 2>/dev/null)\" ]; then echo present > '{when}'; else echo gone > '{when}'; fi ;;\n  status) exit {status} ;;\n  ls) cat <<'JSON'\n{ls}\nJSON\n  ;;\nesac\n",
            log.display(),
            when = base.join("checkout").display(),
        );
        let shim = bin.join("herdr-app");
        fs::write(&shim, script).unwrap();
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();

        // No daemon: `wt` then removes the checkout only, whatever the host has.
        let docker = bin.join("docker");
        fs::write(&docker, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&docker, fs::Permissions::from_mode(0o755)).unwrap();

        // `herdr` lists worktrees from `herdr.json` (absent: empty) and logs.
        let herdr = bin.join("herdr");
        let herdr_script = format!(
            "#!/bin/sh\necho \"$*\" >> '{log}'\ncase \"$2\" in\n  list) cat '{json}' 2>/dev/null || echo '{{\"result\": {{\"worktrees\": []}}}}' ;;\n  remove) git -C \"$HERDR_REPO\" worktree remove --force \"$(cat '{json}.path')\" ;;\nesac\n",
            log = base.join("herdr.log").display(),
            json = base.join("herdr.json").display(),
        );
        fs::write(&herdr, herdr_script).unwrap();
        fs::set_permissions(&herdr, fs::Permissions::from_mode(0o755)).unwrap();

        let fx = Fixture {
            base,
            home,
            repo,
            bin,
            log,
        };
        fx.git(&["init", "-q", "-b", "main"]);
        fx.git(&["commit", "-q", "--allow-empty", "-m", "init"]);
        fs::write(
            fx.repo.join(".wt.toml"),
            format!("project = \"{project}\"\n{config}"),
        )
        .unwrap();
        fx
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&self.repo)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    fn wt(&self, args: &[&str]) -> Output {
        self.run(args, None)
    }

    /// Same environment as `wt`, plus one variable.
    fn wt_with(&self, args: &[&str], key: &str, value: &str) -> Output {
        self.run(args, Some((key, value)))
    }

    fn run(&self, args: &[&str], extra: Option<(&str, &str)>) -> Output {
        let path = format!(
            "{}:{}",
            self.bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_wt"));
        cmd.args(args)
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("PATH", path)
            .env("XDG_STATE_HOME", self.base.join("state"))
            .env("XDG_CONFIG_HOME", self.base.join("config"))
            .env("WT_YES", "1")
            .env("WT_NO_HERDR", "1") // never reach the real Herdr server
            .env("HERDR_REPO", &self.repo);
        if let Some((key, value)) = extra {
            cmd.env(key, value);
        }
        cmd.output().unwrap()
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn worktree(&self, root: &str, project: &str, slug: &str) -> PathBuf {
        self.home.join(root).join(project).join(slug)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn ok(out: &Output) {
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn is_worktree(fx: &Fixture, path: &Path) -> bool {
    let out = Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .current_dir(&fx.repo)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).contains(&path.to_string_lossy().into_owned())
}

#[test]
fn the_default_workspace_is_plain_git_and_never_calls_herdr_app() {
    let fx = Fixture::new("wsdef", "", 0, "{}");
    ok(&fx.wt(&["up", "feat/one"]));

    let path = fx.worktree(".herdr/worktrees", "wsdef", "feat-one");
    assert!(path.is_dir() && is_worktree(&fx, &path));
    assert!(fx.calls().is_empty(), "{:?}", fx.calls());
}

#[test]
fn herdr_app_up_opens_a_space_without_taking_focus() {
    let fx = Fixture::new("wsapp", "workspace = \"herdr-app\"\n", 0, "{}");
    ok(&fx.wt(&["up", "feat/two"]));

    let path = fx.worktree(".herdr/worktrees", "wsapp", "feat-two");
    assert!(path.is_dir() && is_worktree(&fx, &path));
    assert_eq!(
        fx.calls(),
        [
            "status".to_owned(),
            format!(
                "do space.new --name feat-two --folder {} --focus false",
                path.display()
            ),
        ]
    );
}

#[test]
fn herdr_app_down_closes_the_space_that_holds_the_checkout() {
    let fx = Fixture::new("wsdown", "workspace = \"herdr-app\"\n", 0, "{}");
    ok(&fx.wt(&["up", "feat/three"]));
    let path = fx.worktree(".herdr/worktrees", "wsdown", "feat-three");

    // The app now reports a space for that folder, plus an unrelated one.
    let ls = format!(
        r#"{{"spaces": [{{"id": "other", "folder": "/elsewhere"}}, {{"id": "sp9", "folder": "{}"}}]}}"#,
        path.display()
    );
    let script = fs::read_to_string(fx.bin.join("herdr-app"))
        .unwrap()
        .replace("\n{}\nJSON", &format!("\n{ls}\nJSON"));
    fs::write(fx.bin.join("herdr-app"), script).unwrap();
    fs::write(&fx.log, "").unwrap();

    ok(&fx.wt(&["down", "feat-three", "--force"]));

    assert_eq!(
        fx.calls(),
        ["status", "ls", "do space.close --id sp9 --confirmed true"]
    );
    assert!(!path.exists());
}

#[test]
fn herdr_app_down_leaves_other_spaces_alone() {
    let fx = Fixture::new("wsnone", "workspace = \"herdr-app\"\n", 0, "{}");
    ok(&fx.wt(&["up", "feat/four"]));
    fs::write(&fx.log, "").unwrap();

    ok(&fx.wt(&["down", "feat-four", "--force"]));

    // No space for this folder: nothing is closed, and the checkout still goes.
    assert_eq!(fx.calls(), ["status", "ls"]);
}

#[test]
fn herdr_app_with_no_open_window_still_creates_the_worktree_quietly() {
    let fx = Fixture::new("wsoff", "workspace = \"herdr-app\"\n", 1, "{}");
    let out = fx.wt(&["up", "feat/five"]);
    ok(&out);

    let path = fx.worktree(".herdr/worktrees", "wsoff", "feat-five");
    assert!(path.is_dir() && is_worktree(&fx, &path));
    assert_eq!(fx.calls(), ["status"]);
    assert!(!stderr(&out).contains("warning"), "{}", stderr(&out));

    fs::write(&fx.log, "").unwrap();
    ok(&fx.wt(&["down", "feat-five", "--force"]));
    assert_eq!(fx.calls(), ["status"]);
    assert!(!path.exists());
}

#[test]
fn an_explicit_root_wins_over_the_workspace_default() {
    let fx = Fixture::new("wsroot", "workspace = \"herdr-app\"\n", 0, "{}");
    let root = fx.base.join("custom");
    let config = format!(
        "project = \"wsroot\"\nworkspace = \"herdr-app\"\nroot = \"{}\"\n",
        root.display()
    );
    fs::write(fx.repo.join(".wt.toml"), config).unwrap();
    ok(&fx.wt(&["up", "feat/six"]));

    assert!(root.join("feat-six").is_dir());
    assert!(
        !fx.worktree(".herdr/worktrees", "wsroot", "feat-six")
            .exists()
    );
}

#[test]
fn wt_no_herdr_does_not_switch_off_herdr_app() {
    let fx = Fixture::new("wsflag", "workspace = \"herdr-app\"\n", 0, "{}");
    ok(&fx.wt_with(&["up", "feat/seven"], "WT_NO_HERDR", "1"));

    assert_eq!(fx.calls().len(), 2, "{:?}", fx.calls());
}

#[test]
fn wt_no_herdr_makes_workspace_herdr_a_plain_git_worktree() {
    let fx = Fixture::new("wsherdr", "workspace = \"herdr\"\n", 0, "{}");
    ok(&fx.wt_with(&["up", "feat/eight"], "WT_NO_HERDR", "1"));

    let path = fx.worktree(".herdr/worktrees", "wsherdr", "feat-eight");
    assert!(path.is_dir() && is_worktree(&fx, &path));
    assert!(fx.calls().is_empty(), "{:?}", fx.calls());
}

#[test]
fn an_unknown_workspace_is_rejected_with_the_valid_names() {
    let fx = Fixture::new("wsbad", "workspace = \"nope\"\n", 0, "{}");
    let out = fx.wt(&["up", "feat/nine"]);

    assert!(!out.status.success());
    let err = stderr(&out);
    assert!(err.contains("unknown variant `nope`"), "{err}");
    assert!(err.contains("herdr-app"), "{err}");
    assert!(fx.calls().is_empty());
}

/// Makes the fake app report one space, for `folder`.
fn report_space(fx: &Fixture, id: &str, folder: &Path) {
    let ls = format!(
        r#"{{"spaces": [{{"id": "{id}", "folder": "{}"}}]}}"#,
        folder.display()
    );
    let shim = fx.bin.join("herdr-app");
    let script = fs::read_to_string(&shim)
        .unwrap()
        .replace("\n{}\nJSON", &format!("\n{ls}\nJSON"));
    fs::write(&shim, script).unwrap();
    fs::write(&fx.log, "").unwrap();
}

#[test]
fn the_space_is_closed_only_after_the_checkout_is_gone() {
    let fx = Fixture::new("wsorder", "workspace = \"herdr-app\"\n", 0, "{}");
    ok(&fx.wt(&["up", "feat/ten"]));
    let path = fx.worktree(".herdr/worktrees", "wsorder", "feat-ten");
    report_space(&fx, "sp1", &path);
    fs::write(fx.base.join("checkout.watch"), path.display().to_string()).unwrap();
    let _ = fs::remove_file(fx.base.join("checkout")); // `up` wrote it too

    ok(&fx.wt(&["down", "feat-ten", "--force"]));

    assert!(
        fx.calls()
            .contains(&"do space.close --id sp1 --confirmed true".to_owned()),
        "{:?}",
        fx.calls()
    );
    let seen = fs::read_to_string(fx.base.join("checkout")).unwrap();
    assert_eq!(
        seen.trim(),
        "gone",
        "the space closed while the checkout existed"
    );
}

#[test]
fn down_closes_the_space_even_after_workspace_was_changed() {
    // Created with plain git, then the config opted into herdr-app.
    let fx = Fixture::new("wsswitch", "", 0, "{}");
    ok(&fx.wt(&["up", "feat/eleven"]));
    let path = fx.worktree(".herdr/worktrees", "wsswitch", "feat-eleven");
    fs::write(
        fx.repo.join(".wt.toml"),
        "project = \"wsswitch\"\nworkspace = \"herdr-app\"\n",
    )
    .unwrap();
    report_space(&fx, "sp2", &path);

    ok(&fx.wt(&["down", "feat-eleven", "--force"]));

    assert!(
        fx.calls()
            .contains(&"do space.close --id sp2 --confirmed true".to_owned())
    );
    assert!(!path.exists());
}

#[test]
fn down_closes_the_space_when_workspace_went_from_herdr_app_to_git() {
    let fx = Fixture::new("wsback", "workspace = \"herdr-app\"\n", 0, "{}");
    ok(&fx.wt(&["up", "feat/thirteen"]));
    let path = fx.worktree(".herdr/worktrees", "wsback", "feat-thirteen");
    fs::write(
        fx.repo.join(".wt.toml"),
        "project = \"wsback\"\nworkspace = \"git\"\n",
    )
    .unwrap();
    report_space(&fx, "sp4", &path);

    ok(&fx.wt(&["down", "feat-thirteen", "--force"]));

    assert!(
        fx.calls()
            .contains(&"do space.close --id sp4 --confirmed true".to_owned())
    );
}

#[test]
fn keep_checkout_never_closes_the_space() {
    let fx = Fixture::new("wskeep", "workspace = \"herdr-app\"\n", 0, "{}");
    ok(&fx.wt(&["up", "feat/fourteen"]));
    let path = fx.worktree(".herdr/worktrees", "wskeep", "feat-fourteen");
    report_space(&fx, "sp5", &path);

    ok(&fx.wt(&["down", "feat-fourteen", "--keep-checkout", "--force"]));

    assert!(
        !fx.calls().iter().any(|c| c.contains("space.close")),
        "{:?}",
        fx.calls()
    );
    assert!(path.is_dir());
}

#[test]
fn down_removes_through_herdr_when_it_has_the_worktree_open_whatever_workspace_says() {
    let fx = Fixture::new("wsherd", "", 0, "{}");
    ok(&fx.wt(&["up", "feat/fifteen"]));
    let path = fx.worktree(".herdr/worktrees", "wsherd", "feat-fifteen");
    fs::write(
        fx.base.join("herdr.json"),
        format!(
            r#"{{"result": {{"worktrees": [{{"path": "{}", "open_workspace_id": "ws-1"}}]}}}}"#,
            path.display()
        ),
    )
    .unwrap();
    fs::write(fx.base.join("herdr.json.path"), path.display().to_string()).unwrap();

    // `workspace` is the default (git) and Herdr is allowed, so down uses it.
    let out = fx.run(
        &["down", "feat-fifteen", "--force"],
        Some(("WT_NO_HERDR", "0")),
    );
    ok(&out);

    let log = fs::read_to_string(fx.base.join("herdr.log")).unwrap();
    assert!(
        log.contains("worktree remove --workspace ws-1 --force"),
        "{log}"
    );
    assert!(!path.exists());
}

#[test]
fn down_never_asks_herdr_when_wt_no_herdr_is_set() {
    let fx = Fixture::new("wsnoh", "", 0, "{}");
    ok(&fx.wt(&["up", "feat/sixteen"]));
    ok(&fx.wt(&["down", "feat-sixteen", "--force"]));

    assert!(!fx.base.join("herdr.log").exists());
}

#[test]
fn a_branch_is_deleted_even_when_closing_the_space_ends_the_terminal() {
    let fx = Fixture::new("wshup", "workspace = \"herdr-app\"\n", 0, "{}");
    ok(&fx.wt(&["up", "feat/seventeen"]));
    let path = fx.worktree(".herdr/worktrees", "wshup", "feat-seventeen");
    report_space(&fx, "sp6", &path);
    // Closing a space hangs up the terminal it was run from, like the real app.
    let shim = fx.bin.join("herdr-app");
    let script = fs::read_to_string(&shim).unwrap().replace(
        "  do) if",
        "  do) [ \"$2\" = space.close ] && kill -HUP $PPID; if",
    );
    assert!(script.contains("kill -HUP"), "the shim patch did not apply");
    fs::write(&shim, script).unwrap();

    let _ = fx.wt(&["down", "feat-seventeen", "--force", "--delete-branch"]);

    let out = Command::new("git")
        .args(["branch", "--list", "feat/seventeen"])
        .current_dir(&fx.repo)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).trim().is_empty(),
        "the branch survived: {:?}",
        out
    );
}

#[test]
fn the_space_is_closed_even_when_deleting_the_branch_fails() {
    let fx = Fixture::new("wsbrfail", "workspace = \"herdr-app\"\n", 0, "{}");
    ok(&fx.wt(&["up", "feat/eighteen"]));
    let path = fx.worktree(".herdr/worktrees", "wsbrfail", "feat-eighteen");
    report_space(&fx, "sp7", &path);
    // A `git` that refuses every `branch` command, and runs the real one otherwise.
    let real = Command::new("which").arg("git").output().unwrap().stdout;
    let real = String::from_utf8(real).unwrap();
    let shim = fx.bin.join("git");
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do [ \"$a\" = branch ] && exit 1; done\nexec {} \"$@\"\n",
            real.trim()
        ),
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();

    let out = fx.wt(&["down", "feat-eighteen", "--force", "--delete-branch"]);

    assert!(!out.status.success());
    assert!(
        fx.calls()
            .contains(&"do space.close --id sp7 --confirmed true".to_owned()),
        "{:?}",
        fx.calls()
    );
}
