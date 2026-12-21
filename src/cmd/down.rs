use std::collections::BTreeSet;
use std::env;
use std::io::IsTerminal;
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::cmd::{known_slugs, up};
use crate::config::{self, AppConfig, AppId, Config};
use crate::database;
use crate::docker;
use crate::hooks;
use crate::project::{self, Env, LABEL_PROJECT, LABEL_SLUG};
use crate::services::Kind;
use crate::state::{self, AppState, DatabaseCopy, State};
use crate::{git, herdr, herdr_app};

pub struct Options {
    pub keep_checkout: bool,
    pub delete_branch: bool,
    pub yes: bool,
    pub force: bool,
}

/// What would be removed: resources labelled for this slug, plus any that
/// merely carry the expected name (refused without --force).
struct Target {
    containers: BTreeSet<String>,
    volumes: BTreeSet<String>,
}

pub fn run(slug_arg: Option<&str>, opts: Options) -> Result<()> {
    let main = project::main_root()?;
    let cfg = Config::load(&main)?;
    let docker_ok = docker::ensure_running().is_ok();
    let slug = resolve_slug(&main, &cfg, slug_arg)?;
    let env = Env::new(&cfg, &slug);
    let state = State::load_strict(&env.project, &env.slug)?;

    assert_safe_name(&env, &main)?;
    let target = if docker_ok {
        find_target(&cfg, &env, opts.force)?
    } else {
        println!("Docker is not reachable; only the checkout will be removed");
        Target {
            containers: BTreeSet::new(),
            volumes: BTreeSet::new(),
        }
    };
    assert_not_inside(&env, &main)?;

    let has_checkout = env.path.is_dir();
    // Every app's copies, gathered up front; a state key that is not an app
    // name stops here rather than leave its copies unlisted.
    let copies = state.copies_by_app(&env)?;
    if nothing_to_remove(&target, &copies, has_checkout) {
        State::remove(&env.project, &env.slug);
        bail!("nothing to remove for {slug}");
    }

    describe(&env, &target, &copies);
    if has_checkout && !opts.keep_checkout {
        check_dirty(&env, opts.force)?;
    }
    if opts.delete_branch && opts.keep_checkout {
        bail!("--delete-branch and --keep-checkout contradict each other");
    }
    confirm(&slug, &opts)?;

    // Read before the checkout goes away, so the closing line can name it, and
    // decide while it is still there whether the branch is ours to delete.
    let branch = git::current_branch(&env.path);
    let deletable = branch
        .as_deref()
        .filter(|b| !opts.keep_checkout && is_deletable(&main, &env, b));
    if opts.delete_branch && deletable.is_none() {
        eprintln!("No branch to delete for {slug}.");
    }
    let delete_branch = match deletable {
        Some(branch) => confirm_branch_delete(branch, &opts)?,
        None => false,
    };

    let hooks_ran = before_down(&main, &cfg, &env, &state, branch.as_deref(), opts.force)?;
    if recheck_dirty(hooks_ran, has_checkout, opts.keep_checkout, opts.force) {
        check_dirty(&env, false)
            .context("a before_down hook left changes in the checkout, so nothing was removed")?;
    }

    // Drop the copies before the containers, so a refusal leaves everything
    // intact instead of removing the clones first.
    let protected = protected_databases(&cfg);
    // `dropped` is false when the copies could not be dropped (Docker down, or
    // the source stopped or gone): the state file stays behind so a later run
    // can finish the job.
    let dropped = if copies.is_empty() || !docker_ok {
        copies.is_empty()
    } else {
        // Read only when needed, so an unreadable state of some other
        // project never warns in a worktree that has no `derived`.
        let (others, unreadable) = if reads_other_states(&copies) {
            state::other_targets(&env.project, &env.slug)
        } else {
            Default::default()
        };
        for file in &unreadable {
            eprintln!(
                "warning: {} is unreadable, so no derived database is dropped (one could be its worktree's); the state is kept for a later down",
                file.display()
            );
        }
        let others = unreadable.is_empty().then_some(&others);
        database::drop_all(&copies, opts.force, &protected, others)?
    };

    for name in &target.containers {
        docker::remove_container(name)?;
        println!("Removed {name}");
    }
    for name in &target.volumes {
        docker::remove_volume(name)?;
        println!("Removed {name}");
    }

    if !opts.keep_checkout {
        remove_checkout(&main, &env, opts.force)?;
    }
    match state_after(opts.keep_checkout, dropped) {
        StateAfter::SaveKept => kept_state(&state, docker_ok).save(&env.project, &env.slug)?,
        StateAfter::Remove => State::remove(&env.project, &env.slug),
        StateAfter::Leave => {}
    }

    // The branch first, its result kept: closing the space ends its terminals,
    // which may include this one, so it is the last thing `down` does and
    // anything after it may never run. It closes whatever `workspace` says
    // now, since that may have changed since `up`, and even when the branch
    // step failed.
    let branch_result = finish_branch(&main, branch.as_deref(), delete_branch);
    if !opts.keep_checkout {
        close_app_space(&env.path);
    }
    branch_result
}

/// Every app's `before_down` hooks, in the order `up` runs them, with the
/// checkout still whole. A failure stops `down` before anything is removed;
/// `--force` turns it into a warning. Returns whether any hook ran.
fn before_down(
    main: &Path,
    cfg: &Config,
    env: &Env,
    state: &State,
    branch: Option<&str>,
    force: bool,
) -> Result<bool> {
    let apps = hooked_apps(cfg, state);
    if apps.is_empty() {
        return Ok(false);
    }
    if !env.path.is_dir() {
        eprintln!(
            "warning: {} is gone, so the before_down hooks are skipped",
            env.path.display()
        );
        return Ok(false);
    }
    let advice = hooks::down_advice(
        &cfg.path
            .clone()
            .unwrap_or_else(|| main.join(config::FILE_NAME)),
    );
    let ports = up::web_ports(cfg, state);
    for app in apps {
        let app_state = state.app(&app.id).cloned().unwrap_or_default();
        let vars = hook_env(main, app, env, &app_state, branch, &ports);
        let phase = app.id.key("hooks.before_down");
        if let Err(e) = hooks::run(&phase, &app.hooks.before_down, &env.path, &vars, &advice) {
            if !force {
                return Err(e.context(
                    "nothing was removed; fix the hook, or pass --force to remove anyway",
                ));
            }
            eprintln!("warning: {e:#}; removing anyway (--force)");
        }
    }
    Ok(true)
}

/// Whether to look for uncommitted work again after the hooks, so their
/// leftovers stop `down` here rather than at `git worktree remove`, after the
/// copies are gone. Only a checkout on its way out, and `--force` skips it as
/// it skips the first check.
fn recheck_dirty(hooks_ran: bool, has_checkout: bool, keep_checkout: bool, force: bool) -> bool {
    hooks_ran && has_checkout && !keep_checkout && !force
}

/// The apps whose `before_down` runs, in config order: each one `up`
/// recorded in the state. The default app always has an entry, so it counts
/// when `up` saved something in it, or when no extra app has an entry (it is
/// then the only app `up` could have brought up); `wt up --app b` alone leaves
/// it out. An app the config dropped has no hooks left to run.
fn hooked_apps<'a>(cfg: &'a Config, state: &State) -> Vec<&'a AppConfig> {
    let only_default = state.extras().next().is_none();
    cfg.apps()
        .filter(|app| !app.hooks.before_down.is_empty())
        .filter(|app| match (&app.id, state.app(&app.id)) {
            (_, None) => false,
            (AppId::Default, Some(s)) => {
                only_default
                    || s.app_port.is_some()
                    || !s.ports.is_empty()
                    || !s.databases.is_empty()
            }
            (AppId::Extra(_), Some(_)) => true,
        })
        .collect()
}

/// The variables `up` gives its hooks, rebuilt from the state; whatever the
/// state lacks is left unset.
fn hook_env(
    main: &Path,
    app: &AppConfig,
    env: &Env,
    state: &AppState,
    branch: Option<&str>,
    web_ports: &[(AppId, u16)],
) -> Vec<(String, String)> {
    let mut vars = vec![
        ("WT_SLUG".to_string(), env.slug.clone()),
        ("WT_PATH".into(), env.path.display().to_string()),
        ("WT_MAIN_ROOT".into(), main.display().to_string()),
        ("WT_APP".into(), app.id.label().unwrap_or("").to_string()),
        (
            "WT_APP_DIR".into(),
            up::app_root(app, env).display().to_string(),
        ),
    ];
    if let Some(branch) = branch {
        vars.push(("WT_BRANCH".into(), branch.to_string()));
    }
    if let Some(port) = state.app_port {
        vars.push(("WT_APP_PORT".into(), port.to_string()));
    }
    // Like `up`, only the services the app still configures.
    for (name, port) in &state.ports {
        if let Some(kind) = Kind::from_name(name)
            && app.services.iter().any(|svc| svc.kind == kind)
        {
            vars.push((kind.port_env_var(), port.to_string()));
        }
    }
    // State order keeps each service's primary copy first, as `up` saved it.
    let mut by_kind: Vec<(Kind, Vec<&DatabaseCopy>)> = Vec::new();
    for copy in &state.databases {
        let Some(kind) = Kind::from_name(&copy.service) else {
            continue;
        };
        match by_kind.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, copies)) => copies.push(copy),
            None => by_kind.push((kind, vec![copy])),
        }
    }
    for (kind, copies) in by_kind {
        let upper = kind.name().to_uppercase();
        vars.push((format!("WT_{upper}_DATABASE"), copies[0].target.clone()));
        let pairs: Vec<String> = copies
            .iter()
            .map(|c| format!("{}={}", c.source_db, c.target))
            .collect();
        vars.push((format!("WT_{upper}_DATABASES"), pairs.join(",")));
    }
    for (id, port) in web_ports {
        vars.push((up::app_port_var(id), port.to_string()));
    }
    vars
}

/// Whether any copy has derived patterns, the one thing the other worktrees'
/// states are read for.
fn reads_other_states(copies: &[(Env, &DatabaseCopy)]) -> bool {
    copies.iter().any(|(_, copy)| !copy.derived.is_empty())
}

fn finish_branch(main: &Path, branch: Option<&str>, delete: bool) -> Result<()> {
    let Some(branch) = branch else {
        return Ok(());
    };
    if !delete {
        println!("Branch {branch} was kept.");
        return Ok(());
    }
    git::delete_branch(main, branch)?;
    println!("Deleted branch {branch}.");
    Ok(())
}

/// A slug or branch name, the worktree you are standing in, or a picker.
fn resolve_slug(main: &Path, cfg: &Config, arg: Option<&str>) -> Result<String> {
    if let Some(arg) = arg {
        return Ok(project::slugify(arg));
    }

    let root = project::canon(&cfg.root);
    if let Some(top) = git::toplevel().map(|t| project::canon(&t))
        && top != main
        && top.parent() == Some(root.as_path())
        && let Some(name) = top.file_name()
    {
        return Ok(name.to_string_lossy().into_owned());
    }

    let slugs = known_slugs(main, cfg)?;
    if slugs.is_empty() {
        bail!("no worktree environments found (wt up <branch>)");
    }
    if !std::io::stdin().is_terminal() {
        bail!("pass a slug; one of: {}", slugs.join(", "));
    }
    let choice = dialoguer::Select::new()
        .with_prompt("Which worktree?")
        .items(&slugs)
        .default(0)
        .interact_opt()?;
    match choice {
        Some(i) => Ok(slugs[i].clone()),
        None => bail!("cancelled"),
    }
}

fn assert_safe_name(env: &Env, main: &Path) -> Result<()> {
    let slug = &env.slug;
    if slug.is_empty() || slug.contains(['/', '.']) {
        bail!("refusing to act on the name '{slug}'");
    }
    if env.path == main {
        bail!("refusing to remove the main checkout");
    }
    Ok(())
}

/// The layers that keep `down` off anything it did not create. The labels are
/// the only proof `wt up` made a resource; a matching name proves nothing.
fn find_target(cfg: &Config, env: &Env, force: bool) -> Result<Target> {
    let labels = env.labels();
    let mut labelled = docker::containers_labelled(&labels)?;
    let mut volumes: BTreeSet<String> = docker::volumes_labelled(&labels)?
        .into_iter()
        .map(|v| v.name)
        .collect();
    if let Some(filter) = env.slug_filter() {
        labelled.extend(docker::containers_labelled(&filter)?);
        volumes.extend(
            docker::volumes_labelled(&filter)?
                .into_iter()
                .map(|v| v.name),
        );
    }
    let mut containers: BTreeSet<String> = labelled.iter().map(|c| c.name().to_string()).collect();
    // A short-lived probe gets a random Docker name; its labels prove it is ours.
    let helpers: BTreeSet<String> = labelled
        .iter()
        .filter(|c| env.owns_helper(|k| c.label(k)))
        .map(|c| c.name().to_string())
        .collect();

    for kind in Kind::ALL {
        let name = env.container(kind);
        if !containers.contains(&name)
            && let Some(c) = docker::container(&name)
        {
            if !force && !env.owns(|k| c.label(k)) {
                bail!(
                    "{name} {}; pass --force if it is really yours",
                    not_labelled(env)
                );
            }
            containers.insert(name);
        }
        let name = env.volume(kind);
        if !volumes.contains(&name)
            && let Some(v) = docker::volume(&name)
        {
            if !force && !env.owns(|k| v.label(k)) {
                bail!(
                    "{name} {}; pass --force if it is really yours",
                    not_labelled(env)
                );
            }
            volumes.insert(name);
        }
    }

    let prefix = env.prefix();
    let (sources, source_volumes) = sources(cfg);
    for name in containers.iter().chain(&volumes) {
        if !name.starts_with(&prefix) && !helpers.contains(name) {
            bail!("{name} is outside the {prefix} namespace");
        }
        if sources.contains(name) || source_volumes.contains(name) {
            bail!("refusing to remove {name}: it belongs to the main stack");
        }
    }
    Ok(Target {
        containers,
        volumes,
    })
}

fn not_labelled(env: &Env) -> String {
    let mut text = format!(
        "is not labelled {LABEL_PROJECT}={} and {LABEL_SLUG}={}",
        env.project, env.slug
    );
    if let Some(key) = &env.slug_label {
        text.push_str(&format!(" (or {key}={})", env.slug));
    }
    text
}

/// What `down` does with the state file once it has removed what it could.
#[derive(Debug, PartialEq, Eq)]
enum StateAfter {
    SaveKept,
    Remove,
    Leave,
}

/// Only once every copy is gone may the file change: it is the only record of
/// a copy `drop_all` had to keep (its source gone or stopped, Docker down).
fn state_after(keep_checkout: bool, dropped: bool) -> StateAfter {
    match (dropped, keep_checkout) {
        (false, _) => StateAfter::Leave,
        (true, true) => StateAfter::SaveKept,
        (true, false) => StateAfter::Remove,
    }
}

/// No container, volume, copy or checkout left: `down` only clears the state.
fn nothing_to_remove(target: &Target, copies: &[(Env, &DatabaseCopy)], has_checkout: bool) -> bool {
    target.containers.is_empty() && target.volumes.is_empty() && copies.is_empty() && !has_checkout
}

/// The state `down --keep-checkout` leaves once every copy is gone: each app
/// keeps its web port, since the checkout stays, and loses its copies. Service
/// ports go too, but only when Docker was reachable and their containers were
/// removed; an app left with nothing disappears.
fn kept_state(state: &State, docker_ok: bool) -> State {
    let mut kept = state.clone();
    let clear = |app: &mut AppState| {
        app.databases.clear();
        if docker_ok {
            app.ports.clear();
        }
    };
    kept.all_mut().for_each(clear);
    kept.retain_extras(|app| {
        app.app_port.is_some() || !app.ports.is_empty() || !app.databases.is_empty()
    });
    kept
}

/// Every app's source databases: `down --force` never drops one, whichever
/// app names it.
fn protected_databases(cfg: &Config) -> BTreeSet<String> {
    let mut protected = BTreeSet::new();
    for svc in cfg.services() {
        protected.extend(svc.databases.iter().cloned());
        protected.extend(svc.database.clone());
    }
    protected
}

/// Every app's source container names.
fn source_names(cfg: &Config) -> BTreeSet<String> {
    cfg.services().map(|svc| svc.source.clone()).collect()
}

/// Every app's source containers and every volume they mount.
fn sources(cfg: &Config) -> (BTreeSet<String>, BTreeSet<String>) {
    let containers = source_names(cfg);
    let mut volumes = BTreeSet::new();
    for svc in cfg.services() {
        volumes.extend(svc.volume.clone());
        if let Some(c) = docker::container(&svc.source) {
            volumes.extend(c.volume_mounts().filter_map(|m| m.name.clone()));
        }
    }
    (containers, volumes)
}

/// `git worktree remove` and closing your own Herdr workspace both fail from
/// inside the checkout.
fn assert_not_inside(env: &Env, main: &Path) -> Result<()> {
    let cwd = project::canon(&env::current_dir()?);
    if cwd.starts_with(&env.path) {
        bail!(
            "you are inside {}; run: cd {} && wt down {}",
            env.path.display(),
            main.display(),
            env.slug
        );
    }
    Ok(())
}

fn describe(env: &Env, target: &Target, copies: &[(Env, &DatabaseCopy)]) {
    let sizes = if target.volumes.is_empty() {
        Default::default()
    } else {
        docker::volume_sizes()
    };
    println!("Worktree {}", env.slug);
    for name in &target.containers {
        println!("  container {name}");
    }
    for name in &target.volumes {
        let size = sizes.get(name).map(String::as_str).unwrap_or("?");
        println!("  volume    {name} ({size})");
    }
    for (copy_env, copy) in copies {
        let app = copy_env
            .app
            .label()
            .map(|a| format!(", app {a}"))
            .unwrap_or_default();
        println!(
            "  database {} (source {}, from {}{app})",
            copy.target, copy.source, copy.source_db
        );
        for pattern in &copy.derived {
            println!("    and the databases matching {pattern}");
        }
    }
    if env.path.is_dir() {
        let branch = git::current_branch(&env.path).unwrap_or_else(|| "?".into());
        println!("  checkout  {} (branch {branch})", env.path.display());
    }
}

/// Whether `git branch -D` may take this branch once its checkout is gone: it
/// exists, HEAD is not detached, and no other worktree — the main checkout
/// included — has it checked out.
fn is_deletable(main: &Path, env: &Env, branch: &str) -> bool {
    branch != "HEAD"
        && git::branch_exists(main, branch)
        && matches!(git::holder_of(main, branch), Ok(Some(holder)) if project::canon(&holder) == env.path)
}

fn check_dirty(env: &Env, force: bool) -> Result<()> {
    let dirty = git::dirty(&env.path);
    if dirty.trim().is_empty() {
        return Ok(());
    }
    eprintln!("  uncommitted changes:");
    for line in dirty.lines() {
        eprintln!("    {line}");
    }
    if !force {
        bail!(
            "{} has uncommitted work; commit it or pass --force",
            env.path.display()
        );
    }
    Ok(())
}

/// `--yes` and `WT_YES=1` answer every prompt with its default.
fn assumed_yes(opts: &Options) -> bool {
    opts.yes || env::var("WT_YES").as_deref() == Ok("1")
}

fn confirm(slug: &str, opts: &Options) -> Result<()> {
    if assumed_yes(opts) {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        bail!("refusing to destroy {slug} without a terminal; pass --yes");
    }
    let ok = dialoguer::Confirm::new()
        .with_prompt(format!("Destroy the {slug} environment?"))
        .default(false)
        .interact_opt()?;
    if ok != Some(true) {
        bail!("cancelled");
    }
    Ok(())
}

/// Asked only once the checkout is on its way out. The default is to keep the
/// branch, and only `--delete-branch` asks for it without a prompt.
fn confirm_branch_delete(branch: &str, opts: &Options) -> Result<bool> {
    if opts.delete_branch {
        return Ok(true);
    }
    if assumed_yes(opts) {
        return Ok(false);
    }
    let ok = dialoguer::Confirm::new()
        .with_prompt(format!(
            "Also delete branch {branch}? Commits it has not merged anywhere are lost."
        ))
        .default(false)
        .interact_opt()?;
    Ok(ok == Some(true))
}

/// A failure is only a warning: the checkout is already gone.
fn close_app_space(path: &Path) {
    if !herdr_app::available() {
        return;
    }
    let Some(id) = herdr_app::space_id(path) else {
        return;
    };
    if let Err(e) = herdr_app::close_space(&id) {
        eprintln!("warning: could not close the herdr-app space: {e}");
    }
}

fn remove_checkout(main: &Path, env: &Env, force: bool) -> Result<()> {
    if !env.path.is_dir() {
        git::prune(main)?;
        return Ok(());
    }

    // Looked up by path, whatever `workspace` says now: the worktree may have
    // been created under another setting.
    let open = if herdr::available(main) {
        herdr::workspace_id(main, &env.path)
    } else {
        None
    };
    match open {
        Some(ws) => herdr::remove(&ws)?,
        None => {
            if git::remove(main, &env.path, force).is_err() {
                bail!(
                    "git refused to remove {}; re-run with --force",
                    env.path.display()
                );
            }
        }
    }
    git::prune(main)?;
    println!("Removed {}", env.path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_apps() -> Config {
        Config::from_toml(
            r#"
            [services.postgres]
            database = "main_db"
            [apps.b]
            dir = "b"
            [apps.b.services.postgres]
            source = "b-pg-1"
            mode = "database"
            databases = ["b_one", "b_two"]
            env = { U = "x/{database}" }
            "#,
        )
        .unwrap()
    }

    #[test]
    fn before_down_hooks_see_what_the_state_recorded() {
        use std::collections::BTreeMap;
        let cfg = two_apps();
        let b = &cfg.extras[0];
        let mut env = Env::new(&cfg, "feat-x");
        env.path = "/w/feat-x".into();
        let env = env.with_app(&b.id);
        let state = AppState {
            app_port: Some(3002),
            ports: [("postgres".to_string(), 5432)].into(),
            databases: vec![
                DatabaseCopy {
                    source_db: "b_one".into(),
                    ..copy("wt_myapp_feat_x__b__b_one")
                },
                DatabaseCopy {
                    source_db: "b_two".into(),
                    ..copy("wt_myapp_feat_x__b__b_two")
                },
            ],
        };
        let ports = vec![(AppId::Default, 3001), (b.id.clone(), 3002)];
        let vars: BTreeMap<String, String> =
            hook_env(Path::new("/main"), b, &env, &state, Some("feat/x"), &ports)
                .into_iter()
                .collect();
        assert_eq!(vars["WT_SLUG"], "feat-x");
        assert_eq!(vars["WT_BRANCH"], "feat/x");
        assert_eq!(vars["WT_PATH"], "/w/feat-x");
        assert_eq!(vars["WT_MAIN_ROOT"], "/main");
        assert_eq!(vars["WT_APP"], "b");
        assert_eq!(vars["WT_APP_DIR"], "/w/feat-x/b");
        assert_eq!(vars["WT_APP_PORT"], "3002");
        assert_eq!(vars["WT_POSTGRES_PORT"], "5432");
        assert_eq!(vars["WT_POSTGRES_DATABASE"], "wt_myapp_feat_x__b__b_one");
        assert_eq!(
            vars["WT_POSTGRES_DATABASES"],
            "b_one=wt_myapp_feat_x__b__b_one,b_two=wt_myapp_feat_x__b__b_two"
        );
        assert_eq!(vars["WT_APP_PORT_DEFAULT"], "3001");
        assert_eq!(vars["WT_APP_PORT_B"], "3002");

        // What the state does not have is not set.
        let vars: BTreeMap<String, String> = hook_env(
            Path::new("/main"),
            &cfg.default,
            &env.clone().with_app(&AppId::Default),
            &AppState::default(),
            None,
            &[],
        )
        .into_iter()
        .collect();
        assert_eq!(vars["WT_APP"], "");
        assert_eq!(vars["WT_APP_DIR"], "/w/feat-x");
        for key in [
            "WT_BRANCH",
            "WT_APP_PORT",
            "WT_POSTGRES_PORT",
            "WT_POSTGRES_DATABASE",
        ] {
            assert!(!vars.contains_key(key), "{key}");
        }
    }

    #[test]
    fn before_down_runs_for_the_default_app_and_the_extras_the_state_lists() {
        let cfg = Config::from_toml(
            r#"
            [hooks]
            before_down = [["a"]]
            [apps.b]
            dir = "b"
            [apps.b.hooks]
            before_down = [["b"]]
            [apps.c]
            dir = "c"
            [apps.c.hooks]
            before_down = [["c"]]
            [apps.d]
            dir = "d"
            "#,
        )
        .unwrap();
        let mut state = up_default();
        for name in ["d", "c"] {
            state
                .raw_apps_mut()
                .insert(name.into(), AppState::default());
        }
        let names: Vec<String> = hooked_apps(&cfg, &state)
            .iter()
            .map(|a| a.id.to_string())
            .collect();
        // Config order, as up runs them; b was never brought up, d has none.
        assert_eq!(names, ["default", "c"]);
    }

    #[test]
    fn a_failing_before_down_stops_unless_forced_and_a_missing_checkout_skips() {
        let root = std::env::temp_dir().join(format!("wt-before-down-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let cfg = Config::from_toml(
            r#"
            [hooks]
            before_down = [["sh", "-c", "echo \"$WT_SLUG\" >> ran"], ["false"], ["touch", "after"]]
            "#,
        )
        .unwrap();
        let mut env = Env::new(&cfg, "feat-x");
        env.path = root.clone();
        let state = up_default();
        let run = |force| before_down(Path::new("/main"), &cfg, &env, &state, None, force);

        let e = format!("{:#}", run(false).unwrap_err());
        assert!(e.contains("nothing was removed"), "{e}");
        assert!(e.contains("hooks.before_down[1] failed: false"), "{e}");
        assert!(!root.join("after").exists());
        assert!(run(true).is_ok());
        assert_eq!(
            std::fs::read_to_string(root.join("ran")).unwrap(),
            "feat-x\nfeat-x\n"
        );

        std::fs::remove_dir_all(&root).unwrap();
        assert!(run(false).is_ok());
        assert!(!root.exists());
    }

    #[test]
    fn under_force_a_failing_app_skips_its_later_hooks_and_every_other_app_runs_with_its_own_env() {
        let root = std::env::temp_dir().join(format!("wt-before-down-apps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("b")).unwrap();
        let cfg = Config::from_toml(
            r#"
            [hooks]
            before_down = [["sh", "-c", "env > \"$WT_PATH/env-default\"; false"], ["touch", "default-after"]]
            [apps.b]
            dir = "b"
            [apps.b.services.postgres]
            source = "b-pg-1"
            mode = "database"
            databases = ["b_one"]
            env = { U = "x/{database}" }
            [apps.b.hooks]
            before_down = [["sh", "-c", "env > \"$WT_PATH/env-b\""]]
            "#,
        )
        .unwrap();
        let mut env = Env::new(&cfg, "feat-x");
        env.path = root.clone();
        let mut state = State::default();
        state.default.app_port = Some(3001);
        state.raw_apps_mut().insert(
            "b".into(),
            AppState {
                app_port: Some(3002),
                ports: [("postgres".to_string(), 5432)].into(),
                databases: vec![DatabaseCopy {
                    source_db: "b_one".into(),
                    ..copy("wt_myapp_feat_x__b__b_one")
                }],
            },
        );
        before_down(Path::new("/main"), &cfg, &env, &state, None, true).unwrap();

        assert!(root.join("env-default").is_file());
        assert!(!root.join("b/default-after").exists() && !root.join("default-after").exists());
        let b = std::fs::read_to_string(root.join("env-b")).unwrap();
        for line in [
            "WT_APP=b",
            "WT_APP_PORT=3002",
            "WT_POSTGRES_PORT=5432",
            "WT_POSTGRES_DATABASES=b_one=wt_myapp_feat_x__b__b_one",
            "WT_APP_PORT_DEFAULT=3001",
            "WT_APP_PORT_B=3002",
        ] {
            assert!(b.lines().any(|l| l == line), "{line} missing:\n{b}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_missing_before_down_dir_does_not_point_at_wt_up() {
        let root = std::env::temp_dir().join(format!("wt-before-down-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let cfg =
            Config::from_toml("[hooks]\nbefore_down = [{ run = [\"true\"], dir = \"nope\" }]")
                .unwrap();
        let mut env = Env::new(&cfg, "feat-x");
        env.path = root.clone();
        let e = format!(
            "{:#}",
            before_down(Path::new("/main"), &cfg, &env, &up_default(), None, false).unwrap_err()
        );
        assert!(e.contains("hooks.before_down[0] runs in"), "{e}");
        assert!(e.contains("fix /main/.wt.toml or the checkout"), "{e}");
        assert!(
            !e.contains("wt up") && !e.contains("worktree is kept"),
            "{e}"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A state where `up` brought up the default app.
    fn up_default() -> State {
        let mut state = State::default();
        state.default.app_port = Some(3001);
        state
    }

    fn scratch_root(name: &str) -> std::path::PathBuf {
        let root =
            std::env::temp_dir().join(format!("wt-before-down-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("b")).unwrap();
        root
    }

    #[test]
    fn the_default_app_runs_its_hooks_only_when_up_brought_it_up() {
        let root = scratch_root("extra-only");
        let cfg = Config::from_toml(
            r#"
            [hooks]
            before_down = [["sh", "-c", "touch \"$WT_PATH/default-ran\""]]
            [apps.b]
            dir = "b"
            [apps.b.hooks]
            before_down = [["false"]]
            "#,
        )
        .unwrap();
        let mut env = Env::new(&cfg, "feat-x");
        env.path = root.clone();
        // `wt up --app b` alone: the default app's entry stays empty.
        let mut state = State::default();
        state.raw_apps_mut().insert(
            "b".into(),
            AppState {
                app_port: Some(3002),
                ..Default::default()
            },
        );
        let e = format!(
            "{:#}",
            before_down(Path::new("/main"), &cfg, &env, &state, None, false).unwrap_err()
        );
        assert!(e.contains("apps.b.hooks.before_down[0] failed"), "{e}");
        assert!(!root.join("default-ran").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_one_app_worktree_runs_its_hooks_even_with_an_empty_state_entry() {
        // port_env = "" and no services: `up` saved nothing for the default app.
        let cfg =
            Config::from_toml("[app]\nport_env = \"\"\n[hooks]\nbefore_down = [[\"a\"]]").unwrap();
        let names: Vec<String> = hooked_apps(&cfg, &State::default())
            .iter()
            .map(|a| a.id.to_string())
            .collect();
        assert_eq!(names, ["default"]);
    }

    #[test]
    fn a_config_without_before_down_runs_nothing() {
        let root = scratch_root("none");
        let cfg = Config::from_toml("[hooks]\nsetup = [[\"false\"]]").unwrap();
        let mut env = Env::new(&cfg, "feat-x");
        env.path = root.clone();
        let ran = before_down(Path::new("/main"), &cfg, &env, &up_default(), None, false).unwrap();
        assert!(!ran);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn hooks_get_the_ports_of_configured_services_only() {
        let cfg = two_apps();
        let b = &cfg.extras[0];
        let env = Env::new(&cfg, "feat-x");
        let state = AppState {
            // redis left b's config after up saved its port.
            ports: [("postgres".to_string(), 5432), ("redis".to_string(), 6380)].into(),
            ..Default::default()
        };
        let vars: Vec<String> = hook_env(Path::new("/main"), b, &env, &state, None, &[])
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        assert!(vars.contains(&"WT_POSTGRES_PORT".to_string()), "{vars:?}");
        assert!(!vars.contains(&"WT_REDIS_PORT".to_string()), "{vars:?}");
    }

    #[test]
    fn the_checkout_is_checked_again_only_when_a_hook_ran_and_it_is_going_away() {
        // hooks_ran, has_checkout, keep_checkout, force
        assert!(recheck_dirty(true, true, false, false));
        assert!(!recheck_dirty(false, true, false, false));
        assert!(!recheck_dirty(true, false, false, false));
        assert!(!recheck_dirty(true, true, true, false));
        assert!(!recheck_dirty(true, true, false, true));
    }

    #[test]
    fn every_apps_source_databases_are_protected() {
        let protected = protected_databases(&two_apps());
        assert_eq!(
            protected.into_iter().collect::<Vec<_>>(),
            ["b_one", "b_two", "main_db"]
        );
    }

    #[test]
    fn every_apps_source_container_is_a_source() {
        let names = source_names(&two_apps());
        assert_eq!(
            names.into_iter().collect::<Vec<_>>(),
            ["b-pg-1", "myapp-postgres-1"]
        );
    }

    #[test]
    fn every_apps_copies_are_dropped_with_its_own_env() {
        use crate::config::{AppId, AppName};
        use crate::state::{AppState, DatabaseCopy};
        let cfg = two_apps();
        let env = Env::new(&cfg, "feat-x");
        let copy = |target: &str| DatabaseCopy {
            service: "postgres".into(),
            source: "pg".into(),
            source_db: "app".into(),
            target: target.into(),
            derived: Vec::new(),
        };
        let mut state = State::default();
        state.default.databases.push(copy("wt_myapp_feat_x__app"));
        state.raw_apps_mut().insert(
            "b".into(),
            AppState {
                databases: vec![copy("wt_myapp_feat_x__b__app")],
                ..Default::default()
            },
        );
        let pairs = state.copies_by_app(&env).unwrap();
        let seen: Vec<(Option<&str>, &str)> = pairs
            .iter()
            .map(|(e, c)| (e.app.label(), c.target.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                (None, "wt_myapp_feat_x__app"),
                (Some("b"), "wt_myapp_feat_x__b__app")
            ]
        );
        assert_eq!(pairs[1].0.app, AppId::Extra(AppName::parse("b").unwrap()));
        // A key no app name could be: never guess whose copies those are.
        state.raw_apps_mut().insert(
            "Bad Key".into(),
            AppState {
                databases: vec![copy("x")],
                ..Default::default()
            },
        );
        assert!(state.copies_by_app(&env).is_err());
    }

    fn copy(target: &str) -> crate::state::DatabaseCopy {
        crate::state::DatabaseCopy {
            service: "postgres".into(),
            source: "pg".into(),
            source_db: "app".into(),
            target: target.into(),
            derived: Vec::new(),
        }
    }

    fn three_apps_state() -> State {
        use crate::state::AppState;
        let mut state = State::default();
        state.default.app_port = Some(3001);
        state.default.ports.insert("postgres".into(), 5433);
        state.default.databases.push(copy("a"));
        state.raw_apps_mut().insert(
            "web".into(),
            AppState {
                app_port: Some(8001),
                ports: [("redis".to_string(), 6380)].into(),
                databases: vec![copy("b")],
            },
        );
        state.raw_apps_mut().insert(
            "worker".into(),
            AppState {
                ports: [("postgres".to_string(), 5434)].into(),
                databases: vec![copy("c")],
                ..Default::default()
            },
        );
        state
    }

    #[test]
    fn keeping_the_checkout_keeps_only_web_ports() {
        let kept = kept_state(&three_apps_state(), true);
        assert_eq!(kept.default.app_port, Some(3001));
        assert!(kept.default.ports.is_empty() && kept.default.databases.is_empty());
        assert_eq!(kept.raw_apps().len(), 1, "{kept:?}");
        let web = &kept.raw_apps()["web"];
        assert_eq!(web.app_port, Some(8001));
        assert!(web.ports.is_empty() && web.databases.is_empty());
        assert_eq!(
            toml::to_string(&kept).unwrap(),
            "app_port = 3001\n\n[apps.web]\napp_port = 8001\n"
        );
    }

    #[test]
    fn without_docker_the_service_ports_stay() {
        // No container was touched, so their ports still belong to them.
        let kept = kept_state(&three_apps_state(), false);
        assert_eq!(kept.default.ports["postgres"], 5433);
        assert_eq!(kept.raw_apps()["worker"].ports["postgres"], 5434);
        assert!(kept.raw_apps().values().all(|a| a.databases.is_empty()));
    }

    #[test]
    fn copies_of_an_extra_alone_are_something_to_remove() {
        let cfg = two_apps();
        let env = Env::new(&cfg, "feat-x");
        let mut state = State::default();
        state.raw_apps_mut().insert(
            "b".into(),
            crate::state::AppState {
                databases: vec![copy("wt_myapp_feat_x__b__app")],
                ..Default::default()
            },
        );
        let copies = state.copies_by_app(&env).unwrap();
        let none = Target {
            containers: BTreeSet::new(),
            volumes: BTreeSet::new(),
        };
        assert!(!nothing_to_remove(&none, &copies, false));
        assert!(nothing_to_remove(&none, &[], false));
        assert!(!nothing_to_remove(&none, &[], true));
    }

    #[test]
    fn a_bad_state_key_refuses_only_when_it_holds_copies() {
        let cfg = two_apps();
        let env = Env::new(&cfg, "feat-x");
        let mut state = State::default();
        state.raw_apps_mut().insert(
            "Bad Key".into(),
            crate::state::AppState {
                app_port: Some(8001),
                ..Default::default()
            },
        );
        assert!(state.copies_by_app(&env).unwrap().is_empty());
        state
            .raw_apps_mut()
            .get_mut("Bad Key")
            .unwrap()
            .databases
            .push(copy("x"));
        let e = format!("{:#}", state.copies_by_app(&env).unwrap_err());
        assert!(
            e.starts_with("apps.\"Bad Key\" in ")
                && e.contains("feat-x.toml lists database copies"),
            "{e}"
        );
        assert_eq!(e.matches("state file").count(), 0, "{e}");
    }

    #[test]
    fn the_state_is_only_rewritten_once_every_copy_is_gone() {
        use StateAfter::*;
        // keep_checkout, dropped
        assert_eq!(state_after(true, true), SaveKept);
        assert_eq!(state_after(false, true), Remove);
        // Copies left behind: their only record must stay as it is.
        assert_eq!(state_after(true, false), Leave);
        assert_eq!(state_after(false, false), Leave);
    }

    #[test]
    fn a_container_or_a_volume_is_something_to_remove() {
        let one = |c: &[&str], v: &[&str]| Target {
            containers: c.iter().map(|s| s.to_string()).collect(),
            volumes: v.iter().map(|s| s.to_string()).collect(),
        };
        assert!(!nothing_to_remove(&one(&["c"], &[]), &[], false));
        assert!(!nothing_to_remove(&one(&[], &["v"]), &[], false));
    }

    #[test]
    fn a_copy_listed_twice_is_dropped_once() {
        let cfg = two_apps();
        let env = Env::new(&cfg, "feat-x");
        let mut state = State::default();
        state.default.databases.push(copy("wt_myapp_feat_x__app"));
        state.raw_apps_mut().insert(
            "b".into(),
            crate::state::AppState {
                databases: vec![
                    copy("wt_myapp_feat_x__app"),
                    copy("wt_myapp_feat_x__b__app"),
                ],
                ..Default::default()
            },
        );
        let targets: Vec<&str> = state
            .copies_by_app(&env)
            .unwrap()
            .iter()
            .map(|(_, c)| c.target.as_str())
            .collect();
        assert_eq!(targets, ["wt_myapp_feat_x__app", "wt_myapp_feat_x__b__app"]);
    }

    #[test]
    fn only_a_worktree_with_derived_patterns_reads_the_other_states() {
        let plain = copy("wt_myapp_feat_x__app");
        let with = crate::state::DatabaseCopy {
            derived: vec!["wt_myapp_feat_x__app_*".into()],
            ..copy("wt_myapp_feat_x__app_test")
        };
        let env = Env::new(&two_apps(), "feat-x");
        assert!(!reads_other_states(&[(env.clone(), &plain)]));
        assert!(reads_other_states(&[(env.clone(), &plain), (env, &with)]));
    }
}
