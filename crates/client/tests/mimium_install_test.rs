//! Tests of the installation of mimium, with a program and a server that replace the real ones
#![cfg(unix)]

mod common;

use common::{fake_mimium, package};
use mmmpm_client::plugin::HOST_TARGET;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;
use tempfile::TempDir;
use zip::write::{SimpleFileOptions, ZipWriter};

const MMMPM: &str = env!("CARGO_BIN_EXE_mmmpm");

/// Archive of a release in which `mimium-cli` is `program`
fn archive(version: &str, program: &str) -> Vec<u8> {
    let directory = format!("mimium-v{version}-{HOST_TARGET}");
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let executable = SimpleFileOptions::default().unix_permissions(0o755);
    zip.start_file(format!("{directory}/mimium-cli"), executable)
        .unwrap();
    zip.write_all(program.as_bytes()).unwrap();
    zip.start_file(format!("{directory}/lib/osc.mmm"), executable)
        .unwrap();
    zip.finish().unwrap().into_inner()
}

/// Program that prints its library path and its arguments
fn program(version: &str) -> String {
    format!(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'mimium-cli {version}'; else echo \"$MIMIUM_LIB_PATH|$*\"; exit 3; fi\n"
    )
}

/// Serve releases like GitHub, where the newest one is 4.2.0, and return the address.
fn serve_releases() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        listener
            .incoming()
            .for_each(|stream| answer(stream.unwrap()));
    });
    address
}

fn answer(mut stream: TcpStream) {
    let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
    let request = lines.next().unwrap().unwrap();
    lines.find(|line| line.as_ref().unwrap().is_empty());
    let file = |version: &str| format!("/download/v{version}/mimium-v{version}-{HOST_TARGET}.zip");
    let path = request.split(' ').nth(1).unwrap();
    let (status, body) = match path {
        "/latest" => ("302 Found\r\nLocation: /tag/v4.2.0", Vec::new()),
        "/tag/v4.2.0" => ("200 OK", Vec::new()),
        path if path == file("4.2.0") => ("200 OK", archive("4.2.0", &program("4.2.0"))),
        path if path == file("4.1.0") => ("200 OK", archive("4.1.0", &program("4.1.0"))),
        path if path == file("4.0.0") => (
            "200 OK",
            archive(
                "4.0.0",
                "#!/bin/sh\necho 'libasound.so.2: cannot open' >&2; exit 127\n",
            ),
        ),
        path if path == file("3.0.0") => ("200 OK", b"not an archive".to_vec()),
        _ => ("404 Not Found", Vec::new()),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(&body).unwrap();
}

fn run(program: &Path, home: &Path, directory: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(program);
    command
        .args(arguments)
        .current_dir(directory)
        .env("HOME", home)
        .env_remove("MMMPM_MIMIUM_CLI")
        .env("MIMIUM_LIB_PATH", "/mine");
    command
}

fn install(home: &Path, releases: &str, version: &[&str]) -> Output {
    let arguments = [&["mimium", "install"], version].concat();
    run(Path::new(MMMPM), home, home, &arguments)
        .env("MMMPM_MIMIUM_RELEASES", releases)
        .output()
        .unwrap()
}

fn text(output: &[u8]) -> String {
    String::from_utf8(output.to_vec()).unwrap()
}

#[test]
fn installed_mimium_plays_with_its_library() {
    let temp = TempDir::new().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let releases = serve_releases();
    let proxy = home.join("mimium-cli");
    symlink(MMMPM, &proxy).unwrap();

    let missing = run(&proxy, &home, &home, &["a.mmm"])
        .env("PATH", &home)
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(127));
    assert!(text(&missing.stderr).contains("mmmpm mimium install"));

    let output = install(&home, &releases, &[]);
    assert!(output.status.success(), "{output:?}");
    let version = run(&proxy, &home, &home, &["--version"]).output().unwrap();
    assert_eq!(text(&version.stdout), "mimium-cli 4.2.0\n");

    let library = home.join(".mimium/versions/4.2.0/lib");
    let direct = run(&proxy, &home, &home, &["--no-gui", "a.mmm"])
        .output()
        .unwrap();
    assert_eq!(direct.status.code(), Some(3));
    assert_eq!(
        text(&direct.stdout),
        format!("/mine:{}|--no-gui a.mmm\n", library.display())
    );

    // mimium-cli does not have to be in PATH for this.
    package(&home, "app", "app", "");
    let app = home.join("app");
    let played = run(Path::new(MMMPM), &home, &app, &["play"])
        .output()
        .unwrap();
    assert_eq!(
        text(&played.stdout),
        format!(
            "{0}/mmmpm_packages:/mine:{1}|{0}/app.mmm\n",
            app.display(),
            library.display()
        )
    );

    // An older version replaces it. A selected program takes precedence.
    assert!(install(&home, &releases, &["4.1.0"]).status.success());
    let version = run(&proxy, &home, &home, &["--version"]).output().unwrap();
    assert_eq!(text(&version.stdout), "mimium-cli 4.1.0\n");
    let selected = home.join("selected");
    fake_mimium(&selected, "1");
    let played = run(Path::new(MMMPM), &home, &app, &["play"])
        .env("MMMPM_MIMIUM_CLI", &selected)
        .output()
        .unwrap();
    assert_eq!(text(&played.stdout), format!("{}/app.mmm\n", app.display()));
}

#[test]
fn failed_installation_keeps_the_current_version() {
    let temp = TempDir::new().unwrap();
    let home = temp.path();
    let releases = serve_releases();
    assert!(install(home, &releases, &[]).status.success());

    [
        ("9.9.9", "has no release for"),
        ("3.0.0", "is damaged"),
        ("4.0.0", "libasound2"),
    ]
    .into_iter()
    .for_each(|(version, message)| {
        let output = install(home, &releases, &[version]);
        assert!(!output.status.success());
        let error = text(&output.stderr);
        assert!(error.contains(message), "{error}");
        let default = fs::read_to_string(home.join(".mimium/versions/default")).unwrap();
        assert_eq!(default, "4.2.0\n");
    });
}

/// `add` works without mimium, also if `mimium-cli` in `PATH` is mmmpm.
#[test]
fn proxy_without_mimium_counts_as_not_installed() {
    let temp = TempDir::new().unwrap();
    let home = temp.path();
    symlink(MMMPM, home.join("mimium-cli")).unwrap();
    package(home, "synth", "synth", "");
    let manifest = home.join("synth/mmmpm.toml");
    let content = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, format!("mimium = \">=4.2\"\n{content}")).unwrap();
    package(home, "app", "app", "");
    let output = run(
        Path::new(MMMPM),
        home,
        &home.join("app"),
        &["add", "synth", "--path", "../synth"],
    )
    .env("PATH", home)
    .output()
    .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn proxy_without_mimium_runs_another_one_in_path() {
    let temp = TempDir::new().unwrap();
    let home = temp.path();
    let paths = ["first", "second", "third"].map(|name| home.join(name));
    paths.iter().for_each(|path| fs::create_dir(path).unwrap());
    let proxy = paths[0].join("mimium-cli");
    symlink(MMMPM, &proxy).unwrap();
    let run_in = |path: &[PathBuf]| {
        run(&proxy, home, home, &["--version"])
            .env("PATH", env::join_paths(path).unwrap())
            .output()
            .unwrap()
    };

    fake_mimium(&paths[2].join("mimium-cli"), "1");
    let system = PathBuf::from("/bin");
    let output = run_in(&[paths.as_slice(), &[system]].concat());
    assert_eq!(text(&output.stdout), "mimium-cli 4.2.0\n");

    // Another installation of mmmpm ends the search instead of calling this one again.
    fs::copy(MMMPM, paths[1].join("mimium-cli")).unwrap();
    assert_eq!(run_in(&paths[..2]).status.code(), Some(127));
}

#[test]
fn incomplete_installation_is_replaced() {
    let temp = TempDir::new().unwrap();
    let home = temp.path();
    let releases = serve_releases();
    assert!(install(home, &releases, &[]).status.success());
    let program = home.join(".mimium/versions/4.2.0/mimium-cli");
    fs::remove_file(&program).unwrap();
    assert!(install(home, &releases, &[]).status.success());
    assert!(program.is_file());
}
