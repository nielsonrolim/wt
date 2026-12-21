# wt

English · [Português (Brasil)](README.pt-BR.md)

Gives any app's git worktrees their own databases and web port. `wt up feat/x` creates the worktree and clones the main checkout's development databases into it (Postgres, MySQL/MariaDB, Redis/Valkey, SQLite). Each clone gets its own container by default; with `mode = "database"` the worktree instead gets its own logical databases inside the main instance, with no container at all. `wt` starts each clone on a free port and writes the worktree's `.env` to point at them. `wt down` tears it all down, asking about the branch and keeping it by default.

## Why this exists

Two branches sharing one database step on each other. One branch's migration breaks the other, their seeds get mixed, and one parallel test suite knocks over the other. A worktree isolates the code but not the database. `wt` gives each worktree its own byte-for-byte copy of the development database in seconds. On APFS, clonefile means the copy costs no disk space until something writes to it. Where a container is overkill, `mode = "database"` copies the databases inside the instance that is already running.

Whatever differs between apps lives in a `.wt.toml`. Everything `wt` can find out on its own (image, command, credentials, volume) is read from the source container.

## Installation

Prebuilt binaries for Linux x86_64 and macOS (Intel and Apple Silicon):

```bash
curl -fsSL https://raw.githubusercontent.com/nielsonrolim/wt/main/install.sh | sh
```

The script downloads the latest release, checks its SHA-256 and installs `~/.local/bin/wt`. `WT_VERSION=v0.3.0` pins a release and `WT_INSTALL_DIR` changes where the binary goes.

With Rust:

```bash
cargo binstall --git https://github.com/nielsonrolim/wt wt   # fetches the prebuilt binary
cargo install --git https://github.com/nielsonrolim/wt --locked   # builds from source
cargo install --path . --root ~/.local   # from a clone; installs ~/.local/bin/wt
```

Requires `git` and `docker` (Docker Desktop, OrbStack or colima). Uses `direnv` and `sqlite3` when they are installed, and Herdr only when it is set up for it (`up` follows `workspace`; `down` also uses Herdr when it holds the worktree).

## Quick start

```bash
cd ~/Projects/my-app               # the main checkout, with docker compose running
wt init                            # writes .wt.toml from the compose containers
wt up feat/x                       # worktree + cloned databases + web port
cd ~/.herdr/worktrees/my-app/feat-x && source .envrc
bin/dev                            # or whatever the app runs; it reads PORT and DB_PORT from the env/.env
wt ls                              # lists the worktrees and the state of each
wt down feat-x                     # removes containers, volumes and checkout; the branch stays unless you ask
```

## Commands

### `wt up <branch> [--base REF] [--app NAME]... | [--all]`

Run it from the main checkout. In a monorepo it brings up the default app; `--app <name>` (repeatable, `default` names the top-level app) picks the apps instead, and `--all` brings up every one (see "Several apps in one repo"). If the branch exists, `wt` checks it out; otherwise it creates the branch from `--base` (default `HEAD`). For a branch that already exists, `--base` is ignored with a warning. Running it again is safe. It reuses the worktree, the ports and any volumes it already cloned, and keeps your edits to the worktree's `.env`.

Steps, in order, for every selected app (the default app alone without `--app` or `--all`); steps 3 and 4 run app by app, and steps 5 to 7 finish each phase for every app before the next:

1. Creates the worktree, once and shared by every app, at `<root>/<slug>`, with `git worktree add`, or through Herdr when `workspace = "herdr"` and its server answers. The slug is the branch name lowercased, with every other character turned into `-`, up to 40 characters: `feat/ENG-12_x` → `feat-eng-12-x`. A branch whose slug is already taken by another branch's worktree (`feat/x` and `feat-x`) is refused.
2. Picks the ports: the web port and one per service, each from its own range. It skips ports published by any container (stopped ones included), ports already given to another worktree of any project, and ports something is listening on. A service in `mode = "database"` has no port of its own: it uses the source's published port. Every source is resolved first, so a missing source, an unpublished (or non-loopback) port, a foreign database or a source-database typo aborts before the checkout and the state are created. So does an app `dir` that is not a folder on the branch.
3. Writes each app's env file, copied from the main checkout the first time, and its `.envrc` (in the app's `dir`).
4. Copies the SQLite files and the `app.copy` paths, and refreshes the `app.refresh` paths.
5. Runs `hooks.setup`, then checks the first `after_services` hook's `dir`.
6. For each service, clones the volume and starts the container, or, with `mode = "database"`, copies the logical databases inside the source instance. It then waits until the service is ready and checks that the data came across.
7. Runs `hooks.after_services`.

### `wt down [slug] [--keep-checkout] [--delete-branch] [--yes] [--force]`

Removes the worktree's containers and volumes, the databases it copied inside the source instance, its checkout and its port record. Once the checkout is on its way out, it asks whether to delete the branch too, and keeps it by default. Without a slug, it uses the worktree you are in (and asks you to step out of it), or shows a list to pick from.

Safeguards:

- It removes only resources carrying this worktree's `wt.project` and `wt.slug` labels (or the `docker.slug_label` one, if configured). A container or volume that merely has the expected name is refused, unless you pass `--force`.
- It removes a copied database when its marker names this project and slug, or when it has no marker but the state lists it under the exact name `wt` gives that copy (a database reset erases the marker). A marker naming someone else, or a database that merely has the expected name, is refused without `--force`. All copies are checked before the first is dropped, so a refusal drops nothing. It never drops the source database.
- It never removes a source container or a volume mounted in one.
- It refuses a checkout with uncommitted changes; `--force` overrides this.
- It asks for confirmation, then about the branch. Without a terminal, it requires `--yes` (or `WT_YES=1`). Both answer with the default: keep the branch.
- It runs the `before_down` hooks (see Hooks) after those answers and before the first removal. A failing hook stops `down` with nothing removed; `--force` turns the failure into a warning and goes on.
- It offers the branch only when this worktree's own checkout is going away, and deletes it after the checkout is gone. A branch still checked out somewhere else — the main checkout included — is never touched.
- If Docker is unreachable, or the source is stopped and you pass `--force`, or the source container is gone, the copied databases cannot be dropped: `down` removes the checkout but keeps the state file, so a later run can finish the job. A stopped source without `--force` stops `down` with an error. The source is never started for you.

`--keep-checkout` removes the containers, volumes and copied databases; the worktree and its web port stay, so there is no branch to ask about.

`--delete-branch` skips the prompt and deletes the branch after the checkout is gone, losing commits it never merged anywhere. It cannot be combined with `--keep-checkout`.

### `wt ls`

```
SLUG    BRANCH  WEB   POSTGRES  REDIS  STATUS   DISK
feat-x  feat/x  3001  5433      6380   running  47.69MB+109B
```

| STATUS | Meaning |
|---|---|
| `running` | every container is up |
| `partial` | some containers are up, or some registered database copies are missing |
| `stopped` | containers created, none running |
| `shared` | no container; every database copy registered in the state exists |
| `no-db` | checkout without containers or database copies (`wt up <branch>`, or `--app <name>` for an extra app, creates them) |
| `ready` | app without services, checkout present |
| `unknown` | Docker is unreachable, or a source instance is stopped or gone, and the app has database copies, so `ls` cannot tell |
| `orphan` | resources left behind, checkout gone (`wt down <slug>`) |

`orphan` is decided from the filesystem and wins over `unknown`; a container of the worktree wins over the database verdict, and a stopped or missing source reports `unknown` rather than `no-db`. `wt ls` never changes anything.

With several apps in `.wt.toml`, or a worktree that still has an app the config dropped, `wt ls` adds an `APP` column and a row for each app a worktree has: the default app (`-`) and every extra the state file lists or a container or volume carries in its `wt.app` label, including an app the config no longer has. Each row's ports, status and disk come from that app's own containers, volumes and copies, and its status describes that app only; an app with services that was recorded but never brought up shows `no-db`. A copy listed under two apps shows once, under the app `wt down` drops it with. `wt ls` warns about anything `wt down` would remove that no row shows: copies under a state key that is not an app name, and a resource whose `wt.app` label is not one.

### `wt init [--force]`

Writes a `.wt.toml` from this repo's docker compose containers, matched by image. It also reads the repo's files:

- `Gemfile` → `bundle install`
- `package.json` with `bun.lock`, `pnpm-lock.yaml`, `yarn.lock` or none of them → the matching install
- `bin/rails` → `bin/rails db:prepare`
- git-ignored `*.sqlite3` files in `storage/` and `db/`, except test ones → `[services.sqlite]`
- a `storage/` holding more than its `.keep` → `app.copy`

It won't overwrite an existing `.wt.toml` without `--force`. Review the file before the first `wt up`.

## The `.wt.toml`

`wt` looks, in order, at the path in `WT_CONFIG`, then `<main checkout>/.wt.toml`, then `~/.config/wt/<project>.toml`. The last one is for repos where you can't commit the file. With none of them, `wt up` creates only the worktree, the web port and the `.env`.

Every option, with its default:

```toml
project = "<main checkout's directory name, normalized the way compose does>"
root = "~/.herdr/worktrees/<project>"     # where worktrees live, whatever `workspace` is
workspace = "git"           # "git" | "herdr" | "herdr-app": what creates and shows worktrees

[app]
port_env = "PORT"           # key that receives the web port; "" turns the web port off
port_range = [3001, 3099]
env_file = ".env"           # relative to the worktree root and inside it; copied from the main checkout the first time, then rewritten in place (0600)
envrc = true                # writes an .envrc exporting the web port (skipped if the repo tracks one)
copy = []                   # untracked paths (relative to the worktree root, inside it) copied from the main checkout, never overwritten
refresh = []                # like copy, but replaced whenever the main checkout's file differs; never over the app's env file, .envrc or SQLite files

[services.postgres]         # the same options apply to [services.mysql] and [services.redis]
source = "<project>-postgres-1"   # the source container; defaults to the name compose gives it
mode = "container"                # "database": copy logical databases inside the source instance
# databases = ["<source>"]        # mode = "database": every source database to copy; database is the one-item shorthand
volume = "<detected>"             # the source's data volume (mode = "container" only)
clone = true                      # false: empty volume, or empty databases in database mode
port_range = [5433, 5499]         # mode = "container" only; database mode uses the source's port
env = { DB_HOST = "127.0.0.1", DB_PORT = "{port}" }
database = "postgres"             # postgres in container mode: the check target; in database mode, the one-item shorthand
check_sql = "select 1"            # postgres only: the query that check runs; needs database in container mode, runs on the primary copy in database mode
derived = []                      # mode = "database" only: databases the app makes from a copy's name, which `down` drops with it

[services.sqlite]
files = []                  # required: files relative to the worktree root, inside it

[docker]
legacy_names = false        # true: the Postgres clone is <project>-wt-<slug>, its volume <project>-wt-<slug>-db
# slug_label = "myapp.worktree.slug"   # an extra label holding the slug; unset by default

[hooks]
# dir = "apps/web"          # where hooks run, relative to the worktree; default: its root
setup = []                  # before the services
after_services = []         # once the services are ready
before_down = []            # wt down, after its confirmation and before anything is removed

# [apps.<name>]             # another app of a monorepo; see "Several apps in one repo"
# dir = "apps/<name>"
```

### Services

The key of `[services.<type>]` is the type itself: `postgres`, `mysql`, `redis` or `sqlite`. Any other key is an error, and each app has at most one service of each type. An empty table such as `[services.postgres]` is enough when compose follows its default naming.

The config repeats nothing from compose. `wt` reads the image, entrypoint, command, environment variables, user, working directory, container port, data directory, shared-memory size and ulimits from the source container with `docker inspect`, so the clone always boots exactly like the source. The clone also gets the source's bind mounts (config files, init scripts), always read-only, and its tmpfs mounts. Its other named volumes and anything mounted inside the data directory are left out, so the clone never writes into state the source owns. The data volume is the one mounted at the type's default data directory. Failing that, it is the container's only volume. If there are several and none sits in the default place, set `volume`. Data in a bind mount is not supported. Neither is data split across mounts: `wt up` refuses a source with anything mounted inside its data directory (a `pg_wal` bind, say) or a Postgres with `POSTGRES_INITDB_WALDIR`, because only the data volume is copied and the clone would boot without the rest. Set `clone = false` to give such a service an empty database instead. When the source publishes several ports (MySQL's 3306 and 33060), the clone uses the type's standard port if it is among them, and the lowest TCP port otherwise.

### Database mode

`mode = "database"` gives the worktree its own logical databases inside the source instance instead of a container. No image is booted, no volume is copied, and the source is never stopped. It works for Postgres and MySQL/MariaDB. Redis has no separate databases to copy, and SQLite already is one file: its copy is the whole database.

```toml
[services.postgres]
mode = "database"
databases = ["myapp_development", "myapp_cache"]
env = {
  DATABASE_URL = "postgres://app:app@127.0.0.1:{port}/{database}",
  CACHE_URL    = "postgres://app:app@127.0.0.1:{port}/{database:myapp_cache}",
}
```

- `databases` lists every source database to copy. `database = "x"` is the one-item shorthand; setting both is an error. With neither, `wt` copies the one database the image's own env names (`POSTGRES_DB`/`POSTGRES_USER`, `MYSQL_DATABASE`/`MARIADB_DATABASE`). All of them are copied, so an app with several logical databases needs no extra service.
- The first entry is the primary: `{database}` is its copy, and `check_sql` runs on it. `{database:<source>}` is the copy of another entry. At least one `env` value in this mode must use `{database}` or `{database:<source>}`, or the worktree would write into the source; `wt` refuses the config otherwise.
- Each source database becomes `wt_<project>_<slug>__<source>` (`wt_<project>_<slug>__<app>__<source>` for an extra app), sanitized to `[a-z0-9_]` and at most 63 bytes, with a deterministic hash when it would be longer. The name does not depend on the list order, and two names that map to the same target are refused.
- Ownership is the database itself: a Postgres copy carries `wt.project`, `wt.slug` and `wt.complete` in its database comment; a MySQL copy carries them in a `__wt_meta` table. A marker naming another project or slug is refused by `up` and by `down` (unless `--force`), and so is a database with no marker that the state does not list. The source database is never dropped.
- The copy is a dump written to a file inside the container and restored from it, so a failed dump cannot be mistaken for a finished copy. Postgres uses `pg_dump`/`psql`; MySQL uses `mysqldump`/`mysql` with `--single-transaction --routines --triggers --events` (`--set-gtid-purged=OFF` only on MySQL, not MariaDB), then grants the app user on the new database.
- Re-runs reuse a finished copy. A half-copied database (marker `complete=0`) is dropped and copied again, and only that one.
- App tasks such as `rails db:reset` or Laravel's `migrate:fresh` erase the marker. A copy the state lists under its own name then stays yours: with tables, `up` warns, keeps the data and restores the marker; empty, it is copied again, since there is nothing to lose. A `__wt_meta` table can therefore also reappear after a reset on MySQL.
- Ctrl-C ends the dump or restore running inside the source and leaves the copy at `complete=0`. If `wt` dies without that chance, the next `up` or `down` ends the leftover script before it drops the copy.
- `down` drops every copy recorded in the state, including one whose database left `databases` (`up` warns and keeps it). `--keep-checkout` drops the copies and keeps the checkout. If the source container is gone, `down` keeps the state so a later run can drop the copies once the stack is back.
- `derived` lists the databases the app creates from a copy's name, so `down` drops them too. Rails' parallel tests, for example, make `<copy>_0`, `<copy>_1`… from the test database: `derived = ["{database:myapp_test}_*"]`. Each pattern holds exactly one `{database}` or `{database:<source>}`; the text around it uses `[a-z0-9_]`, and `*` (one or more of those characters) may only follow the copy's name, so every match starts with fixed text and the name, which carries the project and the slug; the text before the name must not start with `wt_`. A `*` matches any word, not only numbers: a database of your own named `<copy>_backup` matches `{database}_*` and goes with the copy. `down` drops a match that has no marker, leaves one carrying this worktree's marker to its own entry, refuses one tagged for someone else without `--force`, and never touches a copy or a source. Two projects can give the same name (`platform` + `coa-x`, `platform-coa` + `x`), so it also skips any name holding a copy that another worktree's state lists, in any project, and drops no derived database at all while one of those state files is unreadable (the state is kept, so a later `down` can finish). Only states under this user's state directory are seen: a worktree whose state lives elsewhere is invisible to that check. A stored pattern that no longer parses, or a copy whose stored name is not the one `wt` gives this worktree, refuses `down`; `--force` drops the copy and skips its patterns. `up` saves the patterns with each copy in the state, so `down` follows what `up` saw; a pattern removed from the config stops applying at the next `up`.
- A copy followed by `derived` patterns gets a name short enough for them: as many bytes as their fixed text, a `*` counting 4, up to 20. Past 63 bytes Postgres truncates a name without a word, and a derived name could land on the copy itself. Copies without patterns keep their name. Adding `derived` to a worktree whose name was already near the limit gives the copy a new name: `up` keeps the old copy with a warning, and `down` drops both; databases the app had derived from the old name are not followed, so drop those by hand.
- Changing a worktree's mode is refused, not migrated: `up` stops with an error and points at `wt down <slug>` when a container or volume of ours (going to database mode) or a registered copy (going back to container mode) is in the way.
- The source must publish its port on loopback: the worktree connects to it at `127.0.0.1:<published port>`. An ephemeral host port changes when the container is recreated, so publish a fixed one if long-lived worktrees rely on it. A worktree keeps the port it recorded until the next `wt up`, which reads the new published port and rewrites the `.env`.

Limitations: the copies are independent, so references between databases (a MySQL view naming another schema, Postgres FDW or dblink) still point at the source. Roles are global to the instance. Postgres databases using the ICU or builtin locale provider are refused; `wt` copies only libc (`LC_COLLATE`/`LC_CTYPE`) databases. There is no clonefile: a logical copy uses real disk. MyISAM tables are not transactional, and concurrent DDL can wait for the dump.

| | Postgres | MySQL/MariaDB | Redis/Valkey | SQLite |
|---|---|---|---|---|
| Images (`wt init`) | `postgres`, `postgis`, `pgvector`, `timescaledb` | `mysql`, `mariadb`, `percona` | `redis`, `valkey`, `keydb`, `redis-stack`, `redis-stack-server` | `*.sqlite3` files |
| Data directory | `/var/lib/postgresql/data`, `/var/lib/postgresql` (18+) | `/var/lib/mysql` | `/data` | — |
| Port range | 5433–5499 | 3307–3399 | 6380–6449 | — |
| Default `env` | `DB_HOST`, `DB_PORT` | `DB_HOST`, `DB_PORT` | `REDIS_URL=redis://127.0.0.1:{port}/0` | — |
| Ready when | `pg_isready` over TCP | `mysqladmin ping` | `redis-cli ping` | — |
| Check | `select 1` on `database`, or `check_sql` | ping | ping | — |
| Database mode | yes | yes | no (no separate databases) | n/a (the file copy is the database) |

In `env`, `{port}` becomes the clone's host port. The values use `127.0.0.1`, not `localhost`, because the clone publishes on IPv4 only and macOS resolves `localhost` to `::1` first.

The ranges don't overlap each other or the web port. Each sits above its database's default port, so a clone never takes the main stack's port.

### The main database during the clone

A byte-for-byte copy needs the database at rest, because a live data directory holds half-written pages. So `wt up` stops the source container (`docker stop`), copies the volume and starts it again. The source is down only for the seconds the copy takes, and comes back even if the copy fails or you press Ctrl-C. This happens only the first time, since re-runs reuse a cloned volume. A half-copied volume (one with neither the `.wt-clone-complete` marker nor the `.worktree-clone-complete` one that `bin/worktree`-style scripts write) is discarded and copied again, unless a container other than a `wt` copy helper is using it: such a volume may hold real data (a `clone = false` worktree, for example), so `wt up` stops with an error and touches nothing. Ctrl-C stops the copy helper and discards its volume before the source comes back. If the marker check itself cannot run, `wt up` stops with an error and leaves the volume alone. A service in `mode = "database"` never stops the source: it takes a consistent dump of each database while the stack keeps running.

SQLite stops nothing: `sqlite3 .backup` takes a consistent copy even while the app has the file open. Without the `sqlite3` CLI, `wt` copies the file along with its `-wal`/`-shm` files. Each file is copied only once; delete the worktree's copy to copy it again.

### `app.copy`

Copies from the main checkout whatever the worktree doesn't have yet, and never overwrites. A file created or changed inside the worktree survives re-runs. On APFS the copy is a clonefile, so a large directory costs no disk space until something writes to it. The typical case is Active Storage blobs in `storage/`, which the cloned database points at.

### `app.refresh`

Like `app.copy`, but a file the main checkout has changed replaces the worktree's copy on every `wt up`. Use it for untracked files you edit in the main checkout and want every worktree to follow, such as git-ignored agent or skill definitions. A file only the worktree has is left alone, and an identical one is not touched. A path can't be in both `copy` and `refresh`.

### `[docker]`

For a repo that already has worktree environments made by another tool, so `wt` can take them over instead of starting a second database next to each.

- `legacy_names = true` names the Postgres clone `<project>-wt-<slug>` and its volume `<project>-wt-<slug>-db`. MySQL and Redis keep the service in the name.
- `slug_label` is an extra label that `up` sets to the slug on every container and volume. `down` and `ls` take it as proof of ownership alongside `wt.project` and `wt.slug`, so environments the other tool labelled with it show up in `ls` and can be torn down. The name must still sit in the `<project>-wt-` namespace.

`wt up` on an existing environment reuses its container and volume, and its published port wins over the state file.

### Hooks

Each hook is a list of arguments (or a table, below), run directly without a shell in the worktree root, or in `hooks.dir` or the hook's own `dir` (below). Hooks run in order, and the first one to fail stops `wt up`.

```toml
[hooks]
setup = [["bundle", "install"], ["bun", "install"]]
after_services = [["bin/rails", "db:prepare"]]
```

Without a shell there are no pipes, `||`, globs or `$VAR`. For those, point at a script in the repo (`["bin/setup"]`) or call the shell explicitly (`["sh", "-c", "…"]`).

In a monorepo, `dir` runs the hooks in a subfolder of the worktree instead of its root. A single hook can override it with the table form `{ run = [...], dir = "..." }`:

```toml
[hooks]
dir = "apps/platform"
setup = [
  ["bundle", "install"],
  { run = ["bun", "install"], dir = "." },   # the bun workspace lives at the root
]
after_services = [["bin/rails", "db:migrate"]]
```

`dir` is optional in the table form: `{ run = [...] }` alone runs in `hooks.dir` (the root when unset). `[[hooks.setup]]` tables work too. `dir` must be relative and stay inside the worktree, symlinks included. It is taken literally: `~` and `$VAR` are not expanded, and `..` is resolved as text before any symlink, so `apps/current/../shared` is `apps/shared` even when `apps/current` is a symlink.

An empty, absolute or escaping `dir` is refused when `.wt.toml` loads, before `wt up` creates anything. Whether the `dir` exists is checked right before its own hook runs, so an earlier hook may create it; before the first hook, `wt up` warns about any later `dir` that does not exist yet. The first `after_services` hook's `dir` is checked as soon as every selected app's `setup` ends, before the services start, so only a `setup` hook can create it. A `dir` that is missing, is not a directory or resolves outside the worktree stops `wt up` at that point, after the worktree exists. The error names the config file `wt` read; fix it (or the checkout) and run `wt up` again. Hooks run with `PWD` set to their `dir` with symlinks resolved, and `WT_PATH` is always the worktree root.

Version managers that use shims (asdf, mise shims) read `.tool-versions` or `mise.toml` from the hook's `dir` and its parents, so they already pick the right versions. One that activates through your shell (`mise activate`, direnv) does not: the hook inherits the `PATH` and other variables set up for the directory where you typed `wt up`. Wrap the command so it resolves in the hook's `dir`, for example `["mise", "exec", "--", "bundle", "install"]` or `["direnv", "exec", ".", "bundle", "install"]`. `mise exec` trusts the config it loads, and trust given in the main checkout carries over to its worktrees (unless mise's paranoid mode is on). direnv allows each path separately, so a new worktree's `.envrc` is blocked until a hook such as `["direnv", "allow", "."]` runs first.

Hooks get these variables in their environment, for their own app: `WT_SLUG`, `WT_BRANCH`, `WT_PATH`, `WT_MAIN_ROOT`, `WT_APP` (the app's name, empty for the default app), `WT_APP_DIR` (its folder), `WT_APP_PORT` (its web port), `WT_APP_PORT_<NAME>` for every app in `.wt.toml` this worktree has a web port for (`WT_APP_PORT_DEFAULT`, `WT_APP_PORT_COA_API`; an app never brought up has none), and `WT_POSTGRES_PORT`/`WT_MYSQL_PORT`/`WT_REDIS_PORT` for the app's own configured services only. In `mode = "database"`, they also get `WT_POSTGRES_DATABASE`/`WT_MYSQL_DATABASE` (the primary copy's name) and `WT_POSTGRES_DATABASES`/`WT_MYSQL_DATABASES` (`source=target,source=target`).

`before_down` hooks let a project clean up what its app created outside the services `wt` manages, such as a database per worktree in a shared server. `wt down` runs them after its confirmation (and the branch question), before it removes any copy, container, volume or the checkout, also with `--keep-checkout`. Each app `wt up` brought up runs its own (the default app counts when the state records its web port, services or copies, or when no other app was brought up; a default app with none of those in a worktree where another app was brought up is skipped), the default app first and then the others in config order, in the checkout with the same `dir` rules. They get the variables above, rebuilt from the state file, with one difference: `WT_<SVC>_DATABASE(S)` list every copy the state holds, including copies of a service the config has since dropped, since `down` drops those too; one the state does not have is left unset, and the env file's own keys are not exported (read the file, as the app does). A failing hook stops `down` with nothing removed and names the command; `--force` prints a warning and removes the rest anyway; the failing app's later hooks are skipped, and the other apps' hooks still run. They do not run when `down` refuses before its confirmation or has nothing to remove, and they are skipped with a warning when the checkout is already gone. A hook should write outside the checkout or to paths git ignores: files it leaves untracked in a checkout that is going away count as uncommitted work and stop `down` with nothing removed. Write them to be idempotent: if `down` fails after them, the next `down` runs them again.

```toml
[hooks]
before_down = [["sh", "-c", ". ./.env && bin/drop-test-databases \"$DB_TEST_NAME\""]]
```

### Several apps in one repo

In a monorepo, the top-level `[app]`, `[services.*]` and `[hooks]` describe the **default app**, exactly as in a one-app repo. Each `[apps.<name>]` table adds another app of the same worktree, with its own env file, copy and refresh paths, services, web port and hooks. A `.wt.toml` without `[apps.*]` is a one-app config.

A one-app config behaves as before, except that paths are now checked in every app, the default one included. A config that loaded in wt 0.4 now fails to load, in `wt up`, `wt ls` and `wt down` alike, when:

- `env_file`, a `copy` or `refresh` path, or a `sqlite.files` entry is empty, absolute, or climbs out of the worktree with `..`;
- `copy` and `refresh` overlap once normalized (`./storage` is `storage`, and `.` covers everything);
- `refresh` covers the app's own env file, `.envrc` or SQLite files, which `refresh` would replace with the main checkout's copy on every run;
- two outputs share a path, such as `env_file = ".envrc"` while the app writes an `.envrc`.

([`examples/monorepo.wt.toml`](examples/monorepo.wt.toml))

```toml
# The default app: apps/platform.
[app]
env_file = "apps/platform/.env"

[services.postgres]
database = "platform_development"

[hooks]
dir = "apps/platform"
setup = [["bundle", "install"], { run = ["bun", "install"], dir = "." }]

# Another app, with its own compose project.
[apps.coa-api]
dir = "apps/coa-api"            # required: the app's folder in the worktree

[apps.coa-api.app]
port_env = "COA_API_PORT"
port_range = [8001, 8099]

[apps.coa-api.services.postgres]
source = "coa-api-postgres-1"
database = "coa_references"

[apps.coa-api.hooks]
setup = [["uv", "sync"]]
```

- `dir` supplies the app's defaults: `env_file` is `<dir>/.env`, hooks run in `<dir>`, and its `.envrc` goes in `<dir>`. Paths you write yourself (`env_file`, `copy`, `refresh`, `sqlite.files`, `hooks.dir`) stay relative to the worktree root.
- An app's tables take the same keys as the top-level ones, except `project`, `root`, `[docker]` and `[apps]`, which describe the whole worktree. Each of its Postgres, MySQL and Redis services must set `source`: the compose default (`<project>-<type>-1`) is the default app's container.
- An app name is lowercase letters and digits, with single dashes between them, at most 30 characters; `default` is reserved.
- `.wt.toml` is refused when two apps would write the same env file, `.envrc` or SQLite file; when one app's `copy` or `refresh` overlaps another's, or covers another app's env file, `.envrc` or SQLite files; when two apps use one source in different modes; and when two apps copy from one source in `mode = "database"` without naming their databases (`database` or `databases`), or both name the same database (a worktree gets one copy of each source database; on MySQL, names that differ only in case count as the same).

`wt up <branch>` brings up the default app only, and says which apps it left alone. `wt up <branch> --app coa-api` brings up coa-api (repeat `--app` for more, `default` names the top-level app), and `--all` brings up every app. The checkout is shared, so the first run creates it whatever the app. An app's run touches only its own containers, volumes, copies, env file, `.envrc`, copied files and hooks, and keeps every other app's ports and copies in the state. `setup` hooks run for every selected app in config order (default first), then every service comes up, then the `after_services` hooks. A root-level step such as `bun install` goes in the `setup` of every app that needs it. An app's `dir` must be a folder on the branch: a file, a symlink or a submodule there is refused before the checkout is created. Run one `wt up` at a time per worktree: two at once can each save the state without the other's app.

An extra app's containers are named `<project>-wt-<slug>.<app>-<type>` and its volumes `<project>-wt-<slug>.<app>-<type>-data`, all labelled `wt.app=<app>`; its database copies are `wt_<project>_<slug>__<app>__<source>`. The default app's names are unchanged, and `legacy_names` applies to it only. `wt ls` shows one row per app a worktree has (an `APP` column, `-` for the default app), each with its own web port, service ports, status and disk. `wt down` removes the whole worktree: every container and volume labelled with its slug and every database copy its state file lists, whatever their app.

The `[apps.*]` tables are checked by `wt up`, `wt ls` and `wt down`, so an invalid one stops all three. wt 0.4 and older refuse `[apps.*]` altogether.

## Examples

**Rails with Postgres, `mode = "container"` (the default)** ([`examples/rails-postgres.wt.toml`](examples/rails-postgres.wt.toml)): each worktree gets its own Postgres container, cloned from the compose one. Postgres in compose and Active Storage on disk.

```toml
[app]
copy = ["storage"]

[services.postgres]

[hooks]
setup = [["bundle", "install"], ["bun", "install"]]
after_services = [["bin/rails", "db:prepare"]]
```

**Rails with Postgres, `mode = "database"`** ([`examples/rails-postgres-database.wt.toml`](examples/rails-postgres-database.wt.toml)): no container per worktree; each worktree gets its own logical databases inside the compose Postgres.

```toml
[app]
copy = ["storage"]

[services.postgres]
mode = "database"
databases = ["myapp_development", "myapp_cache"]
env = {
  DATABASE_URL = "postgres://app:app@127.0.0.1:{port}/{database}",
  CACHE_DATABASE_URL = "postgres://app:app@127.0.0.1:{port}/{database:myapp_cache}",
}

[hooks]
setup = [["bundle", "install"], ["bun", "install"]]
after_services = [["bin/rails", "db:prepare"]]
```

**Rails 8 with SQLite:** no Docker.

```toml
[app]
copy = ["storage"]

[services.sqlite]
files = ["storage/development.sqlite3"]

[hooks]
setup = [["bundle", "install"]]
after_services = [["bin/rails", "db:prepare"]]
```

**Node with MySQL and Redis:** the app reads `DATABASE_URL`, and the cache starts empty.

```toml
[services.mysql]
env = { DATABASE_URL = "mysql://root:root@127.0.0.1:{port}/app" }

[services.redis]
clone = false

[hooks]
setup = [["pnpm", "install"]]
after_services = [["pnpm", "prisma", "migrate", "deploy"]]
```

## What lives where

| What | Where |
|---|---|
| Worktree | `<root>/<slug>` (default `~/.herdr/worktrees/<project>/<slug>`) |
| Containers | `<project>-wt-<slug>-<type>` (an extra app's: `<project>-wt-<slug>.<app>-<type>`, also labelled `wt.app`), labelled `wt.project`, `wt.slug`, `wt.service` (and `slug_label`, if set). Short-lived copy and probe helpers also carry `wt.helper`; `ls` does not count them and `down` removes any left behind |
| Volumes | `<project>-wt-<slug>-<type>-data` (an extra app's: `<project>-wt-<slug>.<app>-<type>-data`), with the same labels |
| Copied databases (`mode = "database"`) | `wt_<project>_<slug>__<source>` (an extra app's: `wt_<project>_<slug>__<app>__<source>`), inside the source instance, proven by the database comment / `__wt_meta` and recorded in the state |
| Ports | `~/.local/state/wt/<project>/<slug>.toml` (honours `XDG_STATE_HOME`) |

With `docker.legacy_names`, Postgres is `<project>-wt-<slug>` and its volume `<project>-wt-<slug>-db`.

Ports live outside the checkout so they never show up in `git status`. A re-run reuses the ports in that file. Because the file records every port handed out, two worktrees created while their servers are stopped never get the same web port. The same file lists the worktree's database copies, so `wt up` and `wt down` refuse to run while it cannot be read, rather than rewrite or delete it: fix or remove it. `wt ls` warns and goes on.

## Integrations

**Herdr.** With `workspace = "herdr"` (the default is `git`), when `herdr` is installed and its server answers, `wt up` creates the worktree through it. `wt down` removes a worktree through Herdr whenever Herdr has it open, whatever `workspace` says, closing its workspace. The default `root` is `~/.herdr/worktrees/<project>` whatever `workspace` is, so switching to or from Herdr keeps existing worktrees where they are. `WT_NO_HERDR=1` forces plain git, and `WT_TRUST_REPOSITORY=1` passes `--trust-repository` to Herdr.

**Herdr app.** With `workspace = "herdr-app"`, `wt` creates the worktree with plain git and, when the Herdr desktop app's window is open, opens a space named after the slug in the worktree folder without taking focus. `wt down` closes that space last, after the checkout and the branch step (never with `--keep-checkout`), because closing it ends its terminals (this one too, if you run `wt down` from inside the space). `wt down` looks the space up by folder whatever `workspace` says now, so changing the setting after `wt up` does not leave one behind. The app has no worktree commands of its own, so nothing else changes; with no open window, `wt` skips the space silently. `up` only touches Herdr or the app when `workspace` asks for it; `workspace = "git"` and `WT_NO_HERDR=1` do not stop `wt down` from looking for a space of the app.

**direnv.** The `.envrc` exports only the web port. Many servers (`bin/rails server` and `bin/dev`, for example) read `PORT` from the environment before they load `.env`. `wt` runs `direnv allow` on every rewrite. Leaving out the database port is deliberate: a shell that ran `source .envrc` by hand would keep it after returning to the main checkout, pointing the main checkout at the worktree's database.

**Browser sessions.** Cookies ignore the port, so two worktrees on `localhost` share one session and sign each other out. Open each one on its own subdomain: `http://feat-x.localhost:3001`.

## Upgrading to 0.6

Before 0.6, `wt` used Herdr whenever its server answered. Now the default is `workspace = "git"`; add `workspace = "herdr"` to keep the old behaviour. 0.6.0 put `herdr-app` worktrees in `~/.herdr-app/worktrees/<project>`; since 0.6.1 every `workspace` shares `~/.herdr/worktrees/<project>`, so set `root` to `~/.herdr-app/worktrees/` followed by your project name (`<project>` is not expanded), or move those worktrees with `git worktree move`. Until then `wt down` cannot find the old checkout. `wt down` still removes a worktree through Herdr when Herdr has it open, whatever `workspace` says.

## Environment variables

| Variable | Effect |
|---|---|
| `WT_CONFIG` | explicit path to the `.wt.toml` |
| `WT_NO_HERDR=1` | uses `git worktree` even with `workspace = "herdr"`, and stops `wt down` from asking Herdr (it does not affect `herdr-app`) |
| `WT_TRUST_REPOSITORY=1` | passes `--trust-repository` to `herdr worktree create` |
| `WT_YES=1` | `wt down` without confirmation; the branch is kept |
| `XDG_CONFIG_HOME`, `XDG_STATE_HOME` | where the out-of-repo config and the port registry live |

## Development

```bash
cargo test                          # unit tests
cargo clippy --all-targets -- -D warnings
tests/e2e.sh                        # full cycle against a throwaway compose stack (Postgres + MySQL + Redis + SQLite), in both modes
```

## License

[MIT](LICENSE)
