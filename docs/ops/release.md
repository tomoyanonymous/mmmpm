# Release of the mmmpm command

A release contains archives of `mmmpm` for all systems for which mimium has releases, and the installers in the README. [dist](https://axodotdev.github.io/cargo-dist) builds them in [release.yml](../../.github/workflows/release.yml). The server is not part of it.

`install.sh` and `install.ps1` in [installer](../../installer) are for users. They run `mmmpm-installer.sh` or `mmmpm-installer.ps1`, which dist generates, and then `mmmpm mimium install`. mimium is not in the archives, so that both can be released independently. mmmpm finds its releases by the names of their archives, `mimium-v<version>-<target>.zip`, and by the files inside.

## Publish a release

The repository has to be public, because the installers download the files without signing in.

1. Set `version` under `[workspace.package]` in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, and merge this into `main`. For the first release, also remove the sentence in the README that says that there is none.
2. Open "Release" on the "Actions" page of the repository, and select "Run workflow" on `main`. The tag `dry-run` builds and checks everything without publishing it.
3. Run it again with the tag `v<version>`, such as `v0.1.0`. The tag has to match `Cargo.toml`. The workflow creates the tag and the GitHub release. A version such as `0.1.0-rc.1` becomes a prerelease, which the commands in the README do not install.

Before anything is published, [check-installers.yml](../../.github/workflows/check-installers.yml) installs the files on every system together with the newest release of mimium, and plays a package. Do not replace the files of a published release. Publish a new version instead.

## Change the configuration

`release.yml` is generated. Change `dist-workspace.toml` or `.github/release-setup.yml` instead, and run `dist generate` with the version of dist in `dist-workspace.toml`:

```bash
cargo install cargo-dist --version 0.34.0 --locked
dist generate
```

Every pull request checks that `release.yml` is up to date.

To try a release on your own computer, here on Linux:

```bash
cargo install cargo-about --version 0.9.3 --locked --features cli
scripts/generate_third_party_licenses.sh x86_64-unknown-linux-gnu third-party-licenses
dist build --artifacts=local --target x86_64-unknown-linux-gnu
dist build --artifacts=global
scripts/check_installer.sh target/distrib 0.1.0
```

## Third-party licenses

The archives contain the license notices of all crates in the program. The release fails if a crate has a license that is not listed in `about.toml`. Before adding one, check that it allows this distribution.
