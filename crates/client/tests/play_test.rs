//! Integration tests for path dependencies and the play command

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

fn write(path: PathBuf, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Write a package whose entry file is `<directory>.mmm`.
fn package(workspace: &Path, directory: &str, name: &str, dependencies: &str) {
    write(
        workspace.join(directory).join("mmmpm.toml"),
        &format!(
            "name = \"{name}\"\nversion = \"0.1.0\"\nauthor = \"a\"\nlicense = \"MIT\"\ntype = \"library\"\nentry = \"{directory}.mmm\"\n\n[dependencies]\n{dependencies}"
        ),
    );
    write(
        workspace.join(directory).join(format!("{directory}.mmm")),
        "pub fn value(){ 1.0 }\n",
    );
}

fn mmmpm(directory: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mmmpm"))
        .args(args)
        .current_dir(directory)
        .env_remove("MIMIUM_LIB_PATH")
        .envs(envs.iter().copied())
        .output()
        .unwrap()
}

fn stderr_of_failure(output: Output) -> String {
    assert!(!output.status.success(), "command should fail");
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn install_links_transitive_packages_and_writes_lock() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path();
    package(
        workspace,
        "app",
        "app",
        "my-synth = { path = \"../synth\" }\n",
    );
    package(
        workspace,
        "synth",
        "my-synth",
        "tuning = { path = \"../tuning\", version = \"^0.1\" }\n",
    );
    package(workspace, "tuning", "tuning", "");
    let app = workspace.join("app");

    let output = mmmpm(&app, &["install"], &[]);
    assert!(output.status.success(), "{output:?}");

    assert_eq!(
        app.join("mmmpm_packages/my_synth.mmm")
            .canonicalize()
            .unwrap(),
        workspace.join("synth/synth.mmm").canonicalize().unwrap()
    );
    assert!(app.join("mmmpm_packages/tuning.mmm").is_file());

    let lock = fs::read_to_string(app.join("mmmpm.lock")).unwrap();
    assert!(lock.contains("source = \"path+../synth\""), "{lock}");
    assert!(lock.contains("source = \"path+../tuning\""), "{lock}");
}

#[test]
fn install_removes_only_its_own_links() {
    let temp = TempDir::new().unwrap();
    package(
        temp.path(),
        "app",
        "app",
        "synth = { path = \"../synth\" }\n",
    );
    package(temp.path(), "synth", "synth", "");
    let app = temp.path().join("app");
    assert!(mmmpm(&app, &["install"], &[]).status.success());

    write(app.join("mmmpm_packages/notes.txt"), "mine");
    package(temp.path(), "app", "app", "");
    assert!(mmmpm(&app, &["install"], &[]).status.success());

    assert!(!app.join("mmmpm_packages/synth.mmm").exists());
    assert!(app.join("mmmpm_packages/notes.txt").exists());
}

#[test]
fn install_reports_conflicts() {
    [
        // Two directories provide one package name.
        (
            "a = { path = \"../a\" }\nshared = { path = \"../other\" }\n",
            "Conflicting sources",
        ),
        (
            "shared = { path = \"../shared\", version = \"^2\" }\n",
            "does not satisfy",
        ),
        ("shared = \"^1.0\"\n", "not supported yet"),
        ("renamed = { path = \"../shared\" }\n", "is named 'shared'"),
        (
            "x-y = { path = \"../xy1\" }\nx_y = { path = \"../xy2\" }\n",
            "module name 'x_y'",
        ),
        ("math = { path = \"../math\" }\n", "standard library"),
    ]
    .iter()
    .for_each(|(dependencies, expected)| {
        let temp = TempDir::new().unwrap();
        let workspace = temp.path();
        package(workspace, "app", "app", dependencies);
        package(workspace, "a", "a", "shared = { path = \"../shared\" }\n");
        package(workspace, "shared", "shared", "");
        package(workspace, "other", "shared", "");
        package(workspace, "xy1", "x-y", "");
        package(workspace, "xy2", "x_y", "");
        package(workspace, "math", "math", "");

        let error = stderr_of_failure(mmmpm(&workspace.join("app"), &["install"], &[]));
        assert!(error.contains(expected), "{error}");
        assert!(!workspace.join("app/mmmpm.lock").exists());
    });
}

#[test]
fn add_path_updates_manifest_only_on_success() {
    let temp = TempDir::new().unwrap();
    package(temp.path(), "app", "app", "");
    package(temp.path(), "synth", "synth", "");
    let app = temp.path().join("app");
    let before = fs::read_to_string(app.join("mmmpm.toml")).unwrap();

    stderr_of_failure(mmmpm(&app, &["add", "wrong", "--path", "../synth"], &[]));
    assert_eq!(fs::read_to_string(app.join("mmmpm.toml")).unwrap(), before);

    assert!(mmmpm(&app, &["add", "synth", "--path", "../synth"], &[])
        .status
        .success());
    let after = fs::read_to_string(app.join("mmmpm.toml")).unwrap();
    assert_eq!(
        after,
        format!("{before}synth = {{ path = \"../synth\" }}\n")
    );
    assert!(app.join("mmmpm_packages/synth.mmm").is_file());
}

#[cfg(unix)]
#[test]
fn play_passes_library_path_arguments_and_exit_code() {
    use std::os::unix::fs::PermissionsExt;

    let temp = TempDir::new().unwrap();
    package(
        temp.path(),
        "app",
        "app",
        "synth = { path = \"../synth\" }\n",
    );
    package(temp.path(), "synth", "synth", "");
    let fake = temp.path().join("fake-mimium");
    write(
        fake.clone(),
        "#!/bin/sh\necho \"$MIMIUM_LIB_PATH|$*\"\nexit 3\n",
    );
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

    let app = temp.path().join("app").canonicalize().unwrap();
    let output = mmmpm(
        &app,
        &["play", "--", "--no-gui"],
        &[
            ("MMMPM_MIMIUM_CLI", fake.to_str().unwrap()),
            ("MIMIUM_LIB_PATH", "/existing"),
        ],
    );
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!(
            "{0}/mmmpm_packages:/existing|--no-gui {0}/app.mmm\n",
            app.display()
        )
    );
}

#[test]
fn play_explains_missing_mimium() {
    let temp = TempDir::new().unwrap();
    package(temp.path(), "app", "app", "");
    let error = stderr_of_failure(mmmpm(
        &temp.path().join("app"),
        &["play"],
        &[("MMMPM_MIMIUM_CLI", "no-such-mimium")],
    ));
    assert!(error.contains("Install mimium"), "{error}");
}

/// Two packages with an internal module of the same name keep their own values.
#[test]
#[ignore = "needs mimium-cli"]
fn play_renders_packages_with_mimium() {
    let song = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-packages/local-deps/song");
    let temp = TempDir::new().unwrap();
    let csv = temp.path().join("out.csv");
    let output = mmmpm(
        &song,
        &[
            "play",
            "--",
            "--no-gui",
            "--times",
            "1",
            "--output-format",
            "csv",
            "--output",
            csv.to_str().unwrap(),
        ],
        &[],
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(csv).unwrap().trim(), "ch0,ch1\n1.0,20.0");
}
