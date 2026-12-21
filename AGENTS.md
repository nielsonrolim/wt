# wt

A CLI that gives each git worktree its own development databases and web port. A service is either a byte-copied container (`mode = "container"`, the default) or a set of logical databases copied inside the source instance (`mode = "database"`). `README.md` (en-US) is the single source for the `.wt.toml` format and user-facing behaviour, so update it alongside any change to either. `README.pt-BR.md` is its translation: carry every README change over to it in the same edit.

## Invariants

- **The source stack is only stopped and started.** A copy needs the source at rest, so `services::prepare_volume` stops it and registers it in `STOPPED`. Every exit path restarts it: right after the copy, `RestoreOnDrop` on error, and the Ctrl-C handler in `main.rs`, which first ends every copy in flight (`services::abort_copies`, `database::abort_copies`) because a helper or `docker exec` does not die with its client. Any new step that stops a source registers it the same way. `mode = "database"` never stops the source: its copy is a dump taken while the server runs.
- **Labels are the proof of ownership.** `down` removes a container or volume only when its `wt.project` and `wt.slug` labels match, or when the `docker.slug_label` the repo configured holds the slug. `Env::owns` is the one place that decides. A matching name proves nothing and needs `--force`. Every resource `up` creates carries `wt.project`, `wt.slug` and `wt.service`, plus `docker.slug_label` when set, plus `wt.app` for an extra app (`[apps.<name>]`), whose names are `<project>-wt-<slug>.<app>-<kind>` (volume `…-<kind>-data`); the default app's resources have no `wt.app` and keep their 0.4 names. Ownership stays per worktree: `owns` ignores the app, and `Env::is_its_app` splits a worktree's resources by app. `up` also refuses to reuse a container or volume that `Env::owns` rejects. A copied database carries the same pair in its Postgres database comment or its MySQL `__wt_meta` table; the state file is the registry `down` reads: `State.default.databases` and every `[apps.<name>].databases`, each dropped with its own app's `Env` (`copies_by_app`), so a copy whose service or app left the config is still removed. A table whose key is not an app name and that lists copies refuses `down`, and `up`/`down` refuse an unreadable state file (`State::load_strict`) rather than rewrite or delete the only record of the copies. Three exceptions, all narrow. A container labelled `wt.helper` and owned by the slug is a throwaway: it is the only container `up` may remove to free a half-copied volume (anything else using the volume is a refusal), `down` accepts it whatever its name, and `ls` does not count it. A database with no marker at all is ours when the state lists that exact copy and, for `down`, its target is the name `target_name` gives it, because app tasks like `db:reset` erase the marker; a marker naming someone else always needs `--force`. A database the app derives from a copy's name (`derived`) never carries a marker, so a stored pattern is its proof: `down` drops an unmarked database that one of the copy's patterns in the state matches, and only when the copy's stored target is the name `target_name_within` gives this worktree (`has_own_name`), since every match is safe only because it holds that name. The pattern is checked again when read (the copy's name exactly once, `*` only after it, no `wt_` prefix), and a match is skipped when it is a copy or a source of this worktree, a protected source, or holds a copy target any other state lists (names collide across projects); while another state is unreadable, no derived database is dropped and the state is kept. Only this user's state directory is visible, so a worktree whose state lives elsewhere is not excluded: that is the known limit. One carrying this worktree's marker is left to its own entry, and one naming someone else needs `--force`.
- **The clone boots from the source's own config.** Image, entrypoint, cmd, env, user, working dir, container port, data dir, shm size, ulimits and tmpfs and read-only bind mounts all come from `docker inspect` of the source. The config holds only what cannot be discovered, so a clone can never drift from the stack it copied. In `mode = "database"` the copy inherits the source database's owner, encoding and locale instead.
- **Hooks are argv, run without a shell.** Each is a `config::Hook { argv, dir }`, written as an argv list or `{ run = [...], dir = "..." }`, and executed with `Command::new` in the resolved (canonical) `root.join(dir)`, with `PWD` set to it. `dir` (the hook's own, else `hooks.dir`, else `.`) is stored normalized and never leaves the worktree: config refuses empty or absolute paths and escaping `..`, and `hooks::run`, right before each hook, refuses a dir that is missing, is not a directory, or resolves outside it. `up` also resolves `after_services[0]` right after setup, so a dir nothing can create fails before the sources are touched. Anyone who wants shell features writes `["sh", "-c", …]` themselves. `before_down` is the project's own code, not an exception to the label rule: `down` runs it after `confirm` and the branch question and before the first removal, with the env `up` gives rebuilt from the state, so a failure leaves everything in place (`--force` warns and goes on). `wt` never removes anything on a hook's behalf.
- **Service keys are the four types.** `[services.postgres|mysql|redis|sqlite]`, at most one of each, with no `type` field. `deny_unknown_fields` turns any other key into an error. `redis` is refused in `mode = "database"` (no separate databases to copy) and `sqlite` has no mode (its file copy already is the database).
- **State lives outside the checkout.** Ports go in `$XDG_STATE_HOME/wt/<project>/<slug>.toml`, so `git status` stays clean, and those files are the cross-project registry `ports::find_free` checks. The same file lists the `[[databases]]` copies and their source containers.
- **Re-runs are idempotent.** The published port wins, then the state file, then a free port; a database-mode service uses the source's published port. The `.env` rewrite reproduces itself, and copies never overwrite, except the `app.refresh` paths, where the main checkout wins and a second run copies nothing. A volume finished by either `.wt-clone-complete` or the legacy `.worktree-clone-complete` marker is reused, never recopied. A database copy finished by `complete=1` in its marker is reused; `complete=0` is dropped and copied again, and only that copy. A database removed from `databases` is kept (with a warning) and dropped by `down`.
- **The branch outlives the worktree by default.** `down` asks about it and keeps it; only `--delete-branch` answers yes without a prompt, and `--yes`/`WT_YES=1` means the defaults.
- **A mode change is refused, not migrated.** `up` refuses, before `resolve_ports`, `state.save` and `create_worktree`, when a container-mode service has a container or volume of ours (it is now `mode = "database"`), or when a database-mode state has copies and the service is now `mode = "container"` with no container of ours. Both point at `wt down <slug>`.

## Database mode

`src/database.rs` owns it; `services.rs` stays container-only. `Kind` remains the one place the adapters differ.

- `databases` is the list of source databases; `database` is the one-item shorthand, and setting both is an error. With neither, detect the one the image's env names. `databases[0]` is primary.
- `env` values may use `{database}` (primary) and `{database:<source>}`. Config refuses a database-mode service whose `env` references no database, an unknown source, braces in a name, or `databases` outside database mode.
- Targets are `wt_<project>_<slug>__<source>` for the default app and `wt_<project>_<slug>__<app>__<source>` for an extra (the app is in the hash input when truncated): sanitized, at most 63 bytes, order-independent, hash-suffixed on truncation, and refused when two sources collide. A target is never the source.
- The dump is written to a file inside the container and restored from it, one background step at a time under `set -e` and `wait`, with a `trap` cleanup and a pid file `stop_script` uses to end a script left behind. `drop_copy` always ends that script first. Never a pipe between dump and restore, and no `set -o pipefail`: without it a failed dump would still report success. MySQL clients always pass `-uroot`, since the env holds root's password and the exec user may not be root. MySQL adds `--set-gtid-purged=OFF` only outside MariaDB, always dumps routines/triggers/events, never dumps `__wt_meta` (it would replace the target's `complete=0`), and grants `MYSQL_USER` on the copy.
- Markers: `wt.project`, `wt.slug`, `wt.complete` in the Postgres comment or the `__wt_meta` table, written in the same client run as `CREATE DATABASE`. `Missing` creates, `Reuse` reuses, `Recreate` drops and copies, `Foreign` (a marker naming someone else) is refused (and `down --force` may drop it). `Unmarked` (no marker) is refused unless the state lists the copy; then `plan` turns it into `Adopt` when it has tables (keep the data, restore the marker) or `Recreate` when it is empty (never stamp an empty database complete).
- `down` checks every copy before the first drop, so a refusal drops nothing. Postgres 13+ drops `WITH (FORCE)`.
- `derived` patterns follow one source each (`{database}` the primary). `plan` keeps that copy's name as many bytes short as its largest pattern reserves (fixed text, a `*` counting 4, at most 20), so a derived name never reaches the 63-byte truncation and lands on the copy; with no patterns the name is unchanged. The resolved patterns live on the copy in the state, outside its identity (`is_registered` ignores them, `has_own_name` uses their reserve). `down` drops the derived databases, keyed by source and name, before the copies.
- `config::map_placeholders` is the one tokenizer for env values: validation and `render_env` must agree on what is literal.
- `up` plans and validates every source and target before `state.save` and before the checkout exists. `ls` has one row per app of a worktree (the default, then extras from the state keys and `wt.app` labels, never from the config alone) and applies its precedence to each app's own containers, volumes and copies: `orphan`; `unknown` when Docker is unreachable and copies exist; container status; then the database verdict (`unknown` when a source is stopped or gone, else `shared`/`partial`/`no-db`); then the old `ready`/`no-db`.

## Adding a container adapter

1. Add a `Kind` variant in `src/services.rs` and a match arm in each `Kind` method plus `probe`. The `ranges_do_not_overlap` test enforces port ranges that are disjoint from the others and from 3001–3099.
2. Add the field to `Services` and the entry to the list in `config::resolve_app` (which resolves every app's services, so "at most one of each" holds per app).
3. Add a column to the adapter table in both READMEs.

A new adapter supports `mode = "container"` only. To accept `mode = "database"`, also add the marker, create/copy/drop and existence branches in `src/database.rs`, allow it in `config.rs`, and document it in the adapter table; `state.databases` resolves the service through `Kind::from_name`.

## Commands

```bash
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
tests/e2e.sh          # full cycle; needs Docker and the postgres:16.7-alpine, mariadb:11 and redis:7-alpine images
```

`tests/e2e.sh` builds its own compose project (`wte2e`) in a temp dir and cleans it up. Run `wt up` only against that disposable stack: on a real stack, it stops the developer's database during the copy.

## Agent model selection

When the tool that starts an agent lets you choose its model, use the **standard** tier to produce and the **deep** tier where a mistake is expensive and hard to notice. This is a standing request: set the model explicitly, without asking again.

| Tier | Claude Code | OpenCode Go |
| :--- | :--- | :--- |
| Deep | Opus 5.5 (`opus`) | Kimi K3.1 Pro (`opencode-go/kimi-k3.1-pro`) |
| Standard | Sonnet 5.5 (`sonnet`) | DeepSeek V4.1 Flash (`opencode-go/deepseek-v4.1-flash`) |

The agent definitions under `.claude/agents/` and `.opencode/agents/` already set `model:` to match: `invariant-reviewer` is deep; `adapter-scaffolder`, `docs-parity` and `e2e-runner` are standard. Keep both folders in step when you change one.

| Work | Tier |
| :--- | :--- |
| Plan, architecture, changes to the `.wt.toml` format or a state-file layout | Deep |
| Implementation of a well-specified task | Standard |
| Implementation touching ownership, source stop/restore, database drops or the state file | Deep |
| Code review of ordinary changes | Standard |
| Review of high-risk areas (below) | Deep |
| Final review of a whole diff or release | Deep |
| QA, tests, fixes listed by a review, documentation, README parity | Standard |
| Coordination: commits, PRs, gates, task tracking | Standard |

**High-risk areas:** anything that can remove or stop something that is not ours. That is `Env::owns` and the label checks, `down` (containers, volumes, database copies, `--force`), the stop/restart of a source stack (`RestoreOnDrop`, the Ctrl-C handler, `abort_copies`), the state file (`State::load_strict`, `copies_by_app`), hooks and path handling, and the `workspace` integrations that create or close worktrees.

`tests/e2e.sh` stays required for changes to `up`, `down` or the copy steps, whatever the model.
