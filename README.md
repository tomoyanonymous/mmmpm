# mmmpm: mimium package manager / play music

## Overview

mmmpm is an OSS-friendly package registry and client for the music programming language mimium (https://mimium.org). Packages (works/releases) are authored and signed by creators. Labels are **signed curations**, and the system supports multiple registries so clients can verify signatures across mirrors.

## Links
- Development setup: [Development Guide](./Development.md)
- Protocol & API specification: [docs/spec/README.md](docs/spec/README.md)
- Architecture decisions: [docs/adr](docs/adr)
- Operations notes: [docs/ops](docs/ops)

## Getting Started (users)

### Install the CLI
There is no release yet, so the commands for the installers do not work until the first one. Until then, [build mmmpm from source](#build-from-source).

On Linux (x86_64) and macOS (Apple silicon):

```bash
curl -LsSf https://github.com/tomoyanonymous/mmmpm/releases/latest/download/install.sh | sh
```

On Windows (x86_64), in PowerShell:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/tomoyanonymous/mmmpm/releases/latest/download/install.ps1 | iex"
```

This installs `mmmpm` and the newest release of [mimium](https://mimium.org). `mmmpm` and `mimium-cli` go into `~/.mimium/bin`, which is added to your `PATH`. `MMMPM_NO_MODIFY_PATH=1` leaves `PATH` as it is, and `MMMPM_INSTALL_DIR` selects another directory. On Linux, you need glibc 2.35 or newer, as in Ubuntu 22.04, and the ALSA library, which is in the package `libasound2t64`, `libasound2` or `alsa-lib`.

To update both, run the same command again. On Windows, first stop everything that mimium plays. To use a certain version of mimium, run `mmmpm mimium install`:

```bash
mmmpm mimium install          # the newest version
mmmpm mimium install 4.2.0    # this version
```

mimium is in `~/.mimium/versions`, with one directory for each version. The command `mimium-cli` runs the one that you installed last, together with its standard library. It finds modules of the standard library before files with the same name in a `lib/` directory of your project. If you already have another `mimium-cli`, the order of the directories in your `PATH` decides which one your shell runs. The editor extension for mimium still downloads its own copy, directly into `~/.mimium`. The two do not disturb each other.

If you only want `mmmpm`, use `mmmpm-installer.sh` or `mmmpm-installer.ps1` instead of `install.sh` or `install.ps1` in the commands above. Its `mimium-cli` then runs the next one in your `PATH`. The [releases](https://github.com/tomoyanonymous/mmmpm/releases) also have the archives. To uninstall, delete the directories `~/.mimium/bin` and `~/.mimium/versions`. Do not delete `~/.mmmpm`, which contains your key.

#### Build from source
This works on other systems too, and needs [Rust](https://rustup.rs) and a C compiler. In a copy of this repository:

```bash
cargo install --path ./crates/client --locked
```

`mmmpm mimium install` then installs mimium for `mmmpm play`. For the command `mimium-cli`, add a link with this name to `mmmpm`.

### Initialize a package
Create a new mmmpm package in the current directory:

```bash
mmmpm init <package-name>
```

This generates a `mmmpm.toml` manifest file with:
- **name**: Package identifier (lowercase letters, numbers, hyphens, underscores only)
- **version**: Semantic version (defaults to 0.1.0)
- **authors**: Names of everyone who made the package. `init` enters your name (auto-detected from git config or saved config). At least one name is needed, and the order has no meaning. The names are part of each signed release, but do not decide who can publish: that depends on the [key](#publish-a-package)
- **contact_email**: One email address for questions about the package (optional). `init` enters the address from the same place as your name. It is public once you publish, so remove it if you do not want that
- **license**: License identifier (defaults to MIT)
- **samples_license**: License of the recordings and other samples in the package, if it differs from `license` (optional), such as `CC-BY-4.0`
- **type**: Package type - `library` (reusable) or `work` (standalone composition)
- **entry**: File that dependents load (optional; defaults to `<module name>.mmm` for a library and `main.mmm` for a work)
- **mimium**: Versions of mimium that the package needs (optional)
- **assets**: Large files that are published beside the package (optional, see [Publish a package](#publish-a-package))
- **ai**: Use of generative AI (optional, see [Credit AI models](#credit-ai-models))
- **dependencies**: Package dependencies
- **plugin**: Native plugin (optional, see [Native plugins](#native-plugins))

Example generated `mmmpm.toml`:
```toml
name = "my-synth"
version = "0.1.0"
authors = ["Your Name"]
contact_email = "you@example.com"
license = "MIT"
type = "library"

[dependencies]
# Package in a local directory
my-filter = { path = "../my-filter" }
# Package in a git repository
my-reverb = { git = "https://github.com/someone/my-reverb", tag = "v1.0.0" }
# Package in a registry
my-delay = "^1.0"
```

**Author resolution** (in order):
1. Saved config in `~/.mmmpm/config`
2. Git config (`user.name` and `user.email`)
3. Interactive prompt (saved to config for future use)

### Credit AI models
Declare in `mmmpm.toml` which generative models you used:

```toml
[ai]
code = ["Claude Opus 5.6"] # models that wrote code
samples = []               # no model made samples
```

An empty list says that you used no model, and a missing field says nothing. The declaration is part of each signed release, so it cannot change after you publish. This only declares how you made the package. You can also name a model in `authors`, if you want to credit it as an author.

A registry can have its own rules or recommendations about AI in its policy.

### Add a dependency
Add a package in a local directory:

```bash
mmmpm add my-synth --path ../my-synth
```

Add the package at the root of a git repository, by tag or by full commit hash:

```bash
mmmpm add my-reverb --git https://github.com/someone/my-reverb --tag v1.0.0
mmmpm add my-reverb --git https://github.com/someone/my-reverb --rev <commit hash>
```

Both add the package to `mmmpm.toml` and install it. mmmpm runs your `git`, which has to be installed to download these packages, so private repositories work with the credentials that git already uses. mmmpm does not ask for a user name or password, and other people need their own access to install such a package. Submodules are not downloaded.

Add a package from a registry. Without a version requirement, mmmpm accepts everything compatible with the newest version that works with your system and mimium:

```bash
mmmpm add my-delay
mmmpm add my-delay "^1.0"
```

There is no public registry yet. `--registry <url>` or `MMMPM_REGISTRY` selects one when a project installs its first package from a registry. After that, the project always uses the registry in its `mmmpm.lock`.

mmmpm verifies that the owner of the name signed the release, and that all files are the signed ones.

### Install the dependencies
```bash
mmmpm install
```

This command:
1. Resolves direct and transitive dependencies. Each package name resolves to one package; different sources for one name are an error. For packages in a registry, it selects the newest versions that satisfy all requirements.
2. Links the entry file of each package into `mmmpm_packages/`. Do not commit this directory.
3. Writes the resolved packages to `mmmpm.lock`

`mmmpm.lock` records the commit of each git package, and the exact release and the owner of each package from a registry. Commit this file, so that everyone gets the same code even if a tag is moved or a new version is published later. To get newer versions, use [`mmmpm update`](#update-the-dependencies).

If the owner of a package changed in a way that the previous owner did not sign, mmmpm stops instead of installing new versions. Deleting `mmmpm.lock` also removes this protection.

Packages from git and from registries are downloaded once, into `~/.mmmpm/cache`. Set `MMMPM_CACHE_DIR` to use another directory.

### Update the dependencies
```bash
mmmpm update              # update all packages
mmmpm update my-delay     # update only this package
```

Packages from a registry get the newest versions that the requirements in `mmmpm.toml` allow. A requirement such as `^1.0` never leads to 2.0; to get that, run `mmmpm add my-delay` again. Packages from git get the commit to which their tag points now, together with all other packages from the same repository and tag.

If you name a package, the others keep their versions, unless the new version needs another one of them. If such a combination is not found, the package keeps an older version, and updating all packages can help. mmmpm prints what changed.

### Withdraw a version
```bash
mmmpm yank my-synth 1.0.0           # no project newly selects this version
mmmpm yank my-synth 1.0.0 --undo    # allow it again
```

Use this for a version with a serious bug, after publishing a corrected one. Nothing is deleted, so projects that have the version in `mmmpm.lock` can still install it. If a published file must not be available any more, ask the operator of the registry to remove it.

If you lost your key, create a new one with `mmmpm key new`, and send the output of `mmmpm key request-reset my-synth` to the operator of the registry. The operator decides whether you get the name.

### Play a project
```bash
mmmpm play                    # play the entry file
mmmpm play sketch.mmm         # play another file
mmmpm play -- --backend vm    # pass options to mimium-cli
```

This installs the dependencies and starts `mimium-cli` with `mmmpm_packages/` in `MIMIUM_LIB_PATH`. It uses the mimium that mmmpm installed, or else `mimium-cli` in your `PATH`. Set `MMMPM_MIMIUM_CLI` to use another mimium executable.

### Use a package in mimium code
Refer to a package by its name, with hyphens replaced by underscores:

```rust
use my_synth::*

fn dsp(){
    my_synth::voice(440.0)
}
```

Package names cannot start with a number, and cannot be a mimium keyword or the name of a standard library module such as `filter`.

Inside a package, load your own files with `mod`, not with `use` alone. Modules loaded only by `use` share one namespace for the whole program, so they can collide with a file of the same name in another package.

```rust
mod util

pub fn voice(freq){
    util::shape(freq)
}
```

See [test-packages/local-deps](test-packages/local-deps) for a complete example.

### Publish a package
There is no public registry yet. To try this, [run a registry](./Development.md#2-running-the-server) and select it with `MMMPM_REGISTRY`.

First create the key that signs your packages:

```bash
mmmpm key new         # create a key, protected by a passphrase
mmmpm key show        # print the public key
mmmpm key remember    # keep the passphrase in the keychain of your system
mmmpm key forget      # remove it from the keychain
```

The key is stored in `~/.mmmpm/keys/author`. Keep a copy of this file and its passphrase in a safe place: without them, you cannot publish new versions of your packages. The file has the format of OpenSSH, so `ssh-keygen -p -f ~/.mmmpm/keys/author` changes the passphrase.

`MMMPM_KEY_FILE` selects another file. `MMMPM_KEY_PASSPHRASE` provides the passphrase where there is no terminal, such as in CI.

Then publish the package in the current directory:

```bash
mmmpm publish --dry-run    # only list the files
mmmpm publish              # sign and publish
```

- The first version registers the name of the package for your key. This and every published version are permanent, but you can [withdraw a version](#withdraw-a-version).
- A registry can ask you to confirm your key in the browser. This keeps out automatic registrations, and you agree to the policy of the registry there. If the policy changes, it asks again. `mmmpm publish` shows the address and waits. Without a terminal, it stops: open the address, and publish again.
- Hidden files and files that git ignores are not published.
- A published package can only depend on packages in the same registry.

Large files such as recordings are sent beside the archive of the package, which has a lower size limit. List them, or their directories, in `mmmpm.toml`. `mimium` states the versions of mimium that the package needs:

```toml
assets = ["samples", "cover.png"]
mimium = ">=4.1"
```

Both lines have to be above the first table, such as `[ai]` or `[dependencies]`.

`add`, `install`, `update` and `play` compare `mimium` with the installed version, for the project and for all of its packages. From a registry, mmmpm selects the newest version of a package that works with your mimium. If there is none, or if the version in `mmmpm.lock` does not work, it stops. If mimium is not installed yet, `add`, `install` and `update` skip this check. Only packages with [native plugins](#native-plugins) need it to be installed first.

#### Change the keys of a package
Several keys can own a package. Each of them can publish, and can add and remove other keys:

```bash
mmmpm key list my-synth                   # keys that can publish the package
mmmpm key add my-synth ed25519:...        # let another author publish it too
mmmpm key remove my-synth ed25519:...     # take this right from another key
```

A second key of your own, kept in a safe place, also helps if you lose the first one.

If someone else may have your key, replace it at once in all of your packages:

```bash
mmmpm key rotate my-synth my-delay
```

- This creates a new key and makes it your current one. mmmpm does not know which packages you have, so name all of them. The versions that you published stay valid.
- The old key stays next to the new one, as `author.old-...`. For a package that you forgot, use `mmmpm key rotate my-reverb --from <file of the old key>`.
- If the command is interrupted, repeat it. It continues with the same new key. If the registry refuses the change of a package, the others still get the new key, and mmmpm shows the command for the rest.
- Afterwards, check the keys with `mmmpm key list`. Someone who had your key may have added another one, which stays until you remove it.
- Whoever has the old key can also replace it before you. Then only the operator of the registry can [help](#withdraw-a-version).
- `MMMPM_KEY_PASSPHRASE` is the passphrase of both the old and the new key. For a different one, enter it in the terminal.
- The registry can ask you to agree to its policy with the new key when you publish the next time.

### Native plugins
A package can contain a plugin for mimium that is written in Rust. This needs mimium 4.2.0 or newer.

A plugin runs with all your rights, so mmmpm asks before it uses one for the first time, and again when an update changes the plugin. Your answers are in `~/.mmmpm/allowed-plugins`, with one file for each plugin. In a script without a terminal, `--allow-plugins` of `add`, `install`, `update` and `play` allows the plugins. For a project or package in a local directory, mmmpm does not ask again when the file changes. This lets you rebuild your own plugin, but a plugin that someone else changes in a repository also runs after `git pull`.

mmmpm selects a version of the package that has a plugin for your system and your version of mimium. If you use another version of mimium later, the plugin in `mmmpm.lock` may not fit any more. mmmpm then stops with an error, and `mmmpm update <package>` selects a version that fits.

To provide a plugin, add it to `mmmpm.toml`:

```toml
[plugin]
name = "my_synth_plugin"
abi = "1"
dir = "target/{target}/release"
```

- `name` is the name of the library in Rust. mmmpm derives the file name for each system: `libmy_synth_plugin.so`, `libmy_synth_plugin.dylib`, or `my_synth_plugin.dll`.
- `abi` is what `mimium-cli --print-plugin-abi` prints for the version of mimium with which you built the plugin. mmmpm cannot check it.
- `dir` is the directory of the library inside of the package, where `{target}` stands for the target triple of each system, such as `aarch64-apple-darwin`. Without it, mmmpm uses `plugins/{target}`. The example is where `cargo build --release --target <triple>` puts the library. On macOS, build one file for each architecture instead of a universal library. Git can ignore the directory if you publish the package in a registry. A package that others add with `--git` needs the libraries in the repository.

Build the library for each system, on any computer or CI service, and put the files into these directories. mmmpm publishes every one that it finds. `mmmpm publish --dry-run` lists them, and the systems that are missing.

`mmmpm publish` sends the libraries beside the archive. A published version cannot get more plugins later. `mmmpm play` also loads the plugin of the current project itself.

See [test-packages/native-plugin](test-packages/native-plugin) for a complete example. To play it, first build the plugin in `gain` and copy it to where mmmpm looks for it, here on Linux:

```bash
cargo build --release --target x86_64-unknown-linux-gnu
mkdir -p plugins/x86_64-unknown-linux-gnu
cp target/x86_64-unknown-linux-gnu/release/libexample_gain.so plugins/x86_64-unknown-linux-gnu/
```

Then run `mmmpm play` in `song`.

#### Build with GitHub Actions
If you do not have all systems, GitHub Actions can build the libraries. This is optional, and mmmpm does not depend on it.

1. Copy [build-plugin.yml](.github/workflows/build-plugin.yml) to `.github/workflows/` in the repository of your package. It expects `Cargo.toml` and `Cargo.lock` at the root, and builds for the systems for which mimium has releases.
2. Leave out `dir` in `mmmpm.toml`, so that mmmpm looks into `plugins/{target}`, and add `/plugins` to `.gitignore`.
3. Push it to the default branch, and start the workflow on the "Actions" page of the repository.
4. Delete the libraries of the last version, because the download does not replace them, and mmmpm cannot tell that they are old. Then download the new ones with the [GitHub CLI](https://cli.github.com), and publish from your own computer. Your key does not have to be on GitHub.

```bash
rm -rf plugins
gh run download <run id> --dir plugins
mmmpm publish --dry-run
mmmpm publish
```

## License

[Mozilla Public License 2.0](LICENSE). This does not affect the packages that you publish.

## Contributing

We welcome contributions! See [Development Guide](./Development.md) for environment setup, building from source, running tests, and code style.

## Roadmap

The client comes first: local dependencies, `mmmpm play` and git dependencies (done), then the registry milestones below.

- M0 (scaffolding): workspace compiles; docker-compose for postgres + S3-compatible storage; basic server health endpoint
- M1 (read-only registry): read endpoints for works/releases/labels/label-states/label-releases; store & query in postgres
- M2 (publish with signature verification): POST publish endpoints; signature verification in `crates/common`; label state policy (threshold=1)
- M3 (client install & verify): client fetch/verify/download/sha verify; local cache
- M4 (label UX): trust store for label pubkeys; `label install --latest`
- M5 (hardening): caching headers (ETag); basic rate limiting; audit logs of publish events

## ADRs to write (docs/adr)
- ADR-0002: Label state chain model and verification strictness
- ADR-0004: Multi-registry resolution policy in client

## Open Questions
- Multi-sig threshold support (2-of-3)
- User accounts and web UI
- Payment service integration and license certificates
- OCI adoption as transport layer


