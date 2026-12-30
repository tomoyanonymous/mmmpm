//! Integration tests for git dependencies

mod common;

use common::{mmmpm, package, stderr_of_failure, write};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

/// Workspace with the project `app` and the git repository `synth`, which is tagged `v1`.
///
/// `synth` loads the package `tuning` from a directory in its own repository.
struct Workspace(TempDir);

impl Workspace {
    fn new() -> Self {
        let workspace = Self(TempDir::new().unwrap());
        workspace.package("synth", "tuning = { path = \"libs/tuning\" }\n");
        package(&workspace.path("synth/libs"), "tuning", "tuning", "");
        workspace.git(&["init", "--quiet"]);
        workspace.commit("v1");
        workspace
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.0.path().join(relative)
    }

    fn package(&self, name: &str, dependencies: &str) {
        package(self.0.path(), name, name, dependencies);
    }

    /// URL of `synth`, with separators that need no escape in TOML
    fn url(&self) -> String {
        self.path("synth").display().to_string().replace('\\', "/")
    }

    fn dependency(&self, reference: &str) -> String {
        format!("synth = {{ git = \"{}\", {reference} }}\n", self.url())
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(["-c", "user.name=a", "-c", "user.email=a@example.com"])
            .args(["-c", "commit.gpgSign=false", "-c", "tag.gpgSign=false"])
            .args(["-c", "core.autocrlf=false"])
            .args(args)
            .current_dir(self.path("synth"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    /// Commit every file and point an annotated tag to the commit, whose hash is returned.
    fn commit(&self, tag: &str) -> String {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--message", "change"]);
        self.git(&["tag", "--force", "--annotate", "--message", tag, tag]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with(args, &[])
    }

    /// Run mmmpm with a `PATH` in which there is no git.
    fn run_without_git(&self, args: &[&str]) -> Output {
        self.run_with(args, &[("PATH", self.path("app").to_str().unwrap())])
    }

    fn run_with(&self, args: &[&str], envs: &[(&str, &str)]) -> Output {
        let cache = self.path("cache");
        let cache = ("MMMPM_CACHE_DIR", cache.to_str().unwrap());
        mmmpm(&self.path("app"), args, &[envs, &[cache]].concat())
    }

    fn install(&self) {
        let output = self.run(&["install"]);
        assert!(output.status.success(), "{output:?}");
    }

    fn installed(&self, module: &str) -> String {
        read(&self.path(&format!("app/mmmpm_packages/{module}.mmm")))
    }

    fn lock(&self) -> String {
        read(&self.path("app/mmmpm.lock"))
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

#[test]
fn install_pins_commit_and_then_works_offline() {
    let workspace = Workspace::new();
    let commit = workspace.git(&["rev-parse", "HEAD"]);
    workspace.package("app", &workspace.dependency("tag = \"v1\""));
    workspace.install();

    assert!(workspace.installed("synth").contains("value"));
    assert!(workspace.installed("tuning").contains("value"));
    let lock = workspace.lock();
    assert_eq!(lock.matches(&commit).count(), 2, "{lock}");
    assert!(lock.contains("subdirectory = \"libs/tuning\""), "{lock}");

    fs::rename(workspace.path("synth"), workspace.path("moved")).unwrap();
    workspace.install();
    assert_eq!(workspace.lock(), lock);
}

#[test]
fn moved_tag_is_ignored_until_the_lock_is_removed() {
    let workspace = Workspace::new();
    workspace.package("app", &workspace.dependency("tag = \"v1\""));
    workspace.install();
    let old = workspace.installed("synth");

    write(workspace.path("synth/synth.mmm"), "pub fn value(){ 2.0 }\n");
    let moved = workspace.commit("v1");
    workspace.install();
    assert_eq!(workspace.installed("synth"), old);

    fs::remove_file(workspace.path("app/mmmpm.lock")).unwrap();
    workspace.install();
    assert!(workspace.installed("synth").contains("2.0"));
    assert!(workspace.lock().contains(&moved));
}

#[test]
fn update_follows_a_moved_tag() {
    let workspace = Workspace::new();
    workspace.package("app", &workspace.dependency("tag = \"v1\""));
    workspace.install();
    let update = |args: &[&str]| {
        let output = workspace.run(&[&["update"], args].concat());
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(update(&[]), "Everything is up to date\n");

    // The package in the directory of the repository moves with it.
    write(workspace.path("synth/synth.mmm"), "pub fn value(){ 2.0 }\n");
    let moved = workspace.commit("v1");
    let text = update(&["tuning"]);
    assert!(text.contains("Updated synth 0.1.0 ("), "{text}");
    assert!(text.contains("Updated tuning 0.1.0 ("), "{text}");
    assert!(workspace.installed("synth").contains("2.0"));
    assert_eq!(workspace.lock().matches(&moved).count(), 2);

    let lock = workspace.lock();
    let error = stderr_of_failure(workspace.run(&["update", "unknown"]));
    assert!(error.contains("'unknown' is not in mmmpm.lock"), "{error}");
    assert_eq!(workspace.lock(), lock);
}

#[test]
fn add_git_updates_manifest_only_on_success() {
    let workspace = Workspace::new();
    let commit = workspace.git(&["rev-parse", "HEAD"]);
    workspace.package("app", "");
    let url = workspace.url();
    let manifest = workspace.path("app/mmmpm.toml");
    let before = read(&manifest);

    [
        (vec![], "needs either 'tag' or 'rev'"),
        (vec!["--rev", &commit[..7]], "full commit hash"),
        (vec!["--tag", "v2"], "Tag 'v2' not found"),
        (vec!["--tag", "v*"], "not a valid tag name"),
        (vec!["--rev", &"0".repeat(40)], "git fetch failed"),
    ]
    .iter()
    .for_each(|(reference, expected)| {
        let args = [&["add", "synth", "--git", &url], reference.as_slice()].concat();
        let error = stderr_of_failure(workspace.run(&args));
        assert!(error.contains(expected), "{error}");
        assert_eq!(read(&manifest), before);
    });

    let error =
        stderr_of_failure(workspace.run(&["add", "synth", "--git", "../synth", "--tag", "v1"]));
    assert!(error.contains("not a URL or an absolute path"), "{error}");

    let wrong_url = format!("{url}-missing");
    let error =
        stderr_of_failure(workspace.run(&["add", "synth", "--git", &wrong_url, "--tag", "v1"]));
    assert!(error.contains("Either the URL is wrong"), "{error}");

    let output = workspace.run(&["add", "synth", "--git", &url, "--rev", &commit]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        read(&manifest),
        format!("{before}synth = {{ git = \"{url}\", rev = \"{commit}\" }}\n")
    );
    assert!(workspace.lock().contains(&commit));
}

#[test]
fn install_rejects_different_commits_and_paths_outside_the_repository() {
    let workspace = Workspace::new();
    workspace.package("synth", "outside = { path = \"../..\" }\n");
    workspace.commit("v2");

    workspace.package("effect", &workspace.dependency("tag = \"v1\""));
    workspace.package(
        "app",
        &format!(
            "effect = {{ path = \"../effect\" }}\n{}",
            workspace.dependency("tag = \"v2\"")
        ),
    );
    let error = stderr_of_failure(workspace.run(&["install"]));
    assert!(error.contains("Conflicting sources for 'synth'"), "{error}");

    workspace.package("app", &workspace.dependency("tag = \"v2\""));
    let error = stderr_of_failure(workspace.run(&["install"]));
    assert!(error.contains("outside of the git repository"), "{error}");
}

#[test]
fn only_downloads_need_git() {
    let workspace = Workspace::new();
    let commit = workspace.git(&["rev-parse", "HEAD"]);
    let tag = workspace.dependency("tag = \"v1\"");
    [
        tag.clone(),
        workspace.dependency(&format!("rev = \"{commit}\"")),
    ]
    .iter()
    .for_each(|dependency| {
        workspace.package("app", dependency);
        let error = stderr_of_failure(workspace.run_without_git(&["install"]));
        assert!(error.contains("Install git"), "{error}");
    });

    workspace.package("app", "tuning = { path = \"../synth/libs/tuning\" }\n");
    assert!(workspace.run_without_git(&["install"]).status.success());

    workspace.package("app", &tag);
    workspace.install();
    assert!(workspace.run_without_git(&["install"]).status.success());
}

/// Two tags of one commit stay pinned, although the project uses one copy of the package.
#[test]
fn lock_keeps_every_tag_of_a_commit() {
    let workspace = Workspace::new();
    workspace.git(&["tag", "stable"]);
    workspace.package("effect", &workspace.dependency("tag = \"stable\""));
    workspace.package(
        "app",
        &format!(
            "effect = {{ path = \"../effect\" }}\n{}",
            workspace.dependency("tag = \"v1\"")
        ),
    );
    workspace.install();
    let lock = workspace.lock();

    write(workspace.path("synth/synth.mmm"), "pub fn value(){ 2.0 }\n");
    workspace.commit("v1");
    workspace.install();
    assert_eq!(workspace.lock(), lock);

    fs::rename(workspace.path("synth"), workspace.path("moved")).unwrap();
    workspace.install();
    assert_eq!(workspace.lock(), lock);
}

#[test]
fn conflict_in_one_repository_names_both_directories() {
    let workspace = Workspace::new();
    package(&workspace.path("synth/other"), "tuning", "tuning", "");
    package(
        &workspace.path("synth/libs"),
        "scale",
        "scale",
        "tuning = { path = \"../../other/tuning\" }\n",
    );
    workspace.package(
        "synth",
        "scale = { path = \"libs/scale\" }\ntuning = { path = \"libs/tuning\" }\n",
    );
    workspace.commit("v2");
    workspace.package("app", &workspace.dependency("tag = \"v2\""));

    let error = stderr_of_failure(workspace.run(&["install"]));
    ["libs/tuning", "other/tuning"]
        .iter()
        .for_each(|directory| assert!(error.contains(directory), "{error}"));
}
