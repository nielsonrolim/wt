//! The Herdr desktop app (`herdr-app`), when its window is open. It has no
//! worktree commands, so `wt` creates the checkout with git and only shows it
//! as a space. Every call is best effort: the worktree never depends on it.

use std::path::Path;
use std::process::Command;

use anyhow::{Result, bail};
use serde::Deserialize;

use crate::sh;

/// `status` talks to the running window and fails when none is open; bare
/// `herdr-app` would open one, so never probe with it.
pub fn available() -> bool {
    sh::which("herdr-app") && sh::succeeds(Command::new("herdr-app").arg("status"))
}

/// Opens a space named `name` in `folder` without moving the person's focus.
pub fn open_space(name: &str, folder: &Path) -> Result<()> {
    let mut cmd = Command::new("herdr-app");
    cmd.args(["do", "space.new", "--name", name, "--folder"])
        .arg(folder)
        .args(["--focus", "false"]);
    if sh::output(&mut cmd).is_err() {
        bail!("herdr-app could not open a space for {}", folder.display());
    }
    Ok(())
}

/// The space whose folder is `path`, if one is open.
pub fn space_id(path: &Path) -> Option<String> {
    let out = sh::output(Command::new("herdr-app").arg("ls")).ok()?;
    parse_space_id(&out, path)
}

fn parse_space_id(json: &str, path: &Path) -> Option<String> {
    #[derive(Deserialize)]
    struct Doc {
        #[serde(default)]
        spaces: Vec<Space>,
    }
    #[derive(Deserialize)]
    struct Space {
        id: String,
        folder: Option<String>,
    }

    let doc: Doc = serde_json::from_str(json).ok()?;
    doc.spaces
        .into_iter()
        .find(|s| s.folder.as_deref().is_some_and(|f| Path::new(f) == path))
        .map(|s| s.id)
}

/// Closes the space and ends its terminals; they must not hold the checkout
/// open when git removes it.
pub fn close_space(id: &str) -> Result<()> {
    sh::output(Command::new("herdr-app").args([
        "do",
        "space.close",
        "--id",
        id,
        "--confirmed",
        "true",
    ]))
    .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_space_by_folder() {
        let json = r#"{"spaces": [
            {"id": "sp1", "name": "a", "folder": "/w/a"},
            {"id": "sp2", "name": "b", "folder": null},
            {"id": "sp3", "name": "c", "folder": "/w/c"}
        ]}"#;
        assert_eq!(
            parse_space_id(json, Path::new("/w/c")).as_deref(),
            Some("sp3")
        );
        assert_eq!(parse_space_id(json, Path::new("/w/b")), None);
        assert_eq!(parse_space_id("not json", Path::new("/w/a")), None);
    }

    #[test]
    fn no_spaces_means_no_match() {
        assert_eq!(parse_space_id(r#"{"spaces": []}"#, Path::new("/w/a")), None);
        // `spaces` missing altogether is the `serde(default)` case.
        assert_eq!(parse_space_id("{}", Path::new("/w/a")), None);
    }

    #[test]
    fn folder_must_match_the_whole_path() {
        let json = r#"{"spaces": [{"id": "sp1", "folder": "/w/a"}]}"#;
        // A trailing slash is the same path; a prefix or a relative one is not.
        assert_eq!(
            parse_space_id(json, Path::new("/w/a/")).as_deref(),
            Some("sp1")
        );
        assert_eq!(parse_space_id(json, Path::new("/w")), None);
        assert_eq!(parse_space_id(json, Path::new("/w/ab")), None);
        assert_eq!(parse_space_id(json, Path::new("w/a")), None);
    }

    #[test]
    fn a_space_without_a_folder_field_parses_as_none() {
        let json = r#"{"spaces": [{"id": "sp1"}, {"id": "sp2", "folder": "/w/b"}]}"#;
        assert_eq!(parse_space_id(json, Path::new("/w/a")), None);
        assert_eq!(
            parse_space_id(json, Path::new("/w/b")).as_deref(),
            Some("sp2")
        );
    }
}
