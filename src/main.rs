mod cmd;
mod config;
mod database;
mod docker;
mod envfile;
mod files;
mod git;
mod herdr;
mod herdr_app;
mod hooks;
mod ports;
mod project;
mod services;
mod sh;
mod state;

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::{Parser, Subcommand};

/// A git worktree with its own databases and web port, cloned from the main
/// checkout's development stack (or copied inside its instance).
#[derive(Parser)]
#[command(name = "wt", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a worktree with services and a web port of its own
    ///
    /// An existing branch is checked out; an unknown one is created.
    Up {
        branch: String,
        /// Where a new branch starts from (default: HEAD)
        #[arg(long, value_name = "REF")]
        base: Option<String>,
        /// Bring up this app of a monorepo instead of the default one (repeatable; `default` names the top-level app)
        #[arg(long = "app", value_name = "NAME")]
        apps: Vec<String>,
        /// Bring up every app in .wt.toml
        #[arg(long, conflicts_with = "apps")]
        all: bool,
    },
    /// Remove a worktree's containers, volumes, copied databases and checkout
    ///
    /// The branch is kept unless you ask for it, and without a slug it uses the
    /// worktree you are standing in, or asks.
    Down {
        slug: Option<String>,
        /// Remove only the containers, volumes and copied databases
        #[arg(long)]
        keep_checkout: bool,
        /// Also delete the branch, once the checkout is gone
        #[arg(long)]
        delete_branch: bool,
        /// Skip the confirmation prompts
        #[arg(long)]
        yes: bool,
        /// Also proceed on a dirty checkout or resources without a marker
        #[arg(long)]
        force: bool,
    },
    /// List every worktree environment of this project
    ///
    /// STATUS: running (all containers up), partial, stopped, shared (no
    /// container; every copied database exists), no-db (checkout without
    /// containers or copies), ready (project without services), unknown
    /// (Docker unreachable, or a source stopped or gone, with copies), orphan
    /// (resources left behind, checkout gone: wt down <slug>).
    #[command(visible_alias = "list")]
    Ls,
    /// Write a .wt.toml from the repo's compose containers and toolchain
    Init {
        /// Overwrite an existing .wt.toml
        #[arg(long)]
        force: bool,
    },
}

/// Set as soon as Ctrl-C arrives. Stopping a copy makes the main thread see a
/// failed command, and it must not exit before the handler has cleaned up.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

fn main() -> ExitCode {
    let cli = Cli::parse();

    // A source stopped for a copy must come back even on Ctrl-C, but only once
    // no helper is still reading its data directory.
    let _ = ctrlc::set_handler(|| {
        INTERRUPTED.store(true, Ordering::SeqCst);
        services::abort_copies();
        database::abort_copies();
        services::restore_sources();
        std::process::exit(130);
    });

    let result = match cli.command {
        Command::Up {
            branch,
            base,
            apps,
            all,
        } => cmd::up::run(&branch, base.as_deref(), &apps, all),
        Command::Down {
            slug,
            keep_checkout,
            delete_branch,
            yes,
            force,
        } => cmd::down::run(
            slug.as_deref(),
            cmd::down::Options {
                keep_checkout,
                delete_branch,
                yes,
                force,
            },
        ),
        Command::Ls => cmd::ls::run(),
        Command::Init { force } => cmd::init::run(force),
    };

    // The handler ends the process with 130.
    while INTERRUPTED.load(Ordering::SeqCst) {
        std::thread::park();
    }

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::Cli;

    #[test]
    fn app_and_all_contradict_each_other() {
        assert!(Cli::try_parse_from(["wt", "up", "feat/x", "--app", "b", "--all"]).is_err());
        assert!(
            Cli::try_parse_from(["wt", "up", "feat/x", "--app", "b", "--app", "default"]).is_ok()
        );
        assert!(Cli::try_parse_from(["wt", "up", "feat/x", "--all"]).is_ok());
    }
}
