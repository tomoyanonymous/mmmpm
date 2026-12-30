# ADR-0007: Packages with native plugins

- Status: Accepted. Implemented.
- Date: 2026-12-28

## Context

mimium can load plugins written in Rust from shared libraries, such as `mimium-midi`. A package that calls the functions of such a plugin does not work without it, so mmmpm has to know about plugins, and has to provide the right file for each system.

A plugin currently only works reliably if it was built from the same source of mimium with the same Rust compiler as the host (checked in mimium-rs v4.1.5):

- The exported functions use the C ABI, but the generated code [casts the runtime pointer to `Machine`](https://github.com/mimium-org/mimium-rs/blob/f061b795f234fb304a5f3c19363afde442315bbc/crates/lib/plugins/mimium-plugin-macros/src/lib.rs#L900) and shares [`SessionGlobals`](https://github.com/mimium-org/mimium-rs/blob/f061b795f234fb304a5f3c19363afde442315bbc/crates/lib/mimium-lang/src/interner.rs#L34) with the host. Neither is `repr(C)`, and Rust [can change such a layout with each compilation](https://doc.rust-lang.org/reference/type-layout.html).
- The loader does not compare versions. The host of v4.1.5 loads a plugin of v4.1.0, which was built with another compiler, without a warning.

## Decision

The registry distributes plugins that their authors have built. It never builds or runs code of a package.

### Packages

A plugin is part of a normal package, together with the mimium code that wraps its functions. Other packages use it through `dependencies`, so names, owners and versions work as in [ADR-0005](0005-package-name-ownership.md).

A package that only needs a plugin included in mimium, such as `mimium-midi`, does not depend on another package. It states the version of mimium that it needs, as `mimium = ">=4.1"` in `mmmpm.toml` and `mimium_req` in the release.

### Artifacts

`ArtifactKind` gets the value `plugin`. A release has one such artifact for each supported system, with two more fields, which are required for this kind and not allowed for others:

| Field | Meaning |
|---|---|
| `target` | Rust target triple, such as `aarch64-apple-darwin` |
| `abi` | Identifier of the plugin ABI, compared for equality |

- No two plugins of a release have the same `target` and `abi`.
- The fields are part of the signed payload, so nobody can offer a file for another system.
- Upload and storage follow ADR-0003 without a change. The plugins included in mimium v4.1.5 for Linux have 0.7 to 1.3 MB each when compressed, so several systems fit into the size limit for a release.

### ABI identifier

mimium-rs defines the identifier, exports it from each plugin, and refuses to load a plugin with another one. `mimium-cli` prints it, so that mmmpm can ask for it.

At first, the identifier consisted of the exact versions of mimium and of the Rust compiler. Now that plugins use only `repr(C)` types and function tables, [mimium-rs#225](https://github.com/mimium-org/mimium-rs/pull/225) makes it a number that changes only with the interface. mmmpm treats it as opaque text, so this needs no change of the format.

### Client

- mmmpm selects the highest version in the required range that has a plugin for the system and the ABI. If there is none, it stops with an error that names both, and lists the systems that the package supports.
- `mmmpm.lock` records the release, not the plugin file, so it stays the same on all systems. If the locked release has no matching plugin, mmmpm stops instead of choosing another version.
- A plugin runs with all rights of the user. mmmpm asks before it uses a plugin file for the first time, and remembers the answer for the path of the file. The path of a plugin from a registry contains its digest, so mmmpm asks again when an update changes the plugin. In local directories, the file can change without a new question, as for a program that a developer builds. The question says so. Trusting the owner of a name instead would need fewer answers. But `mmmpm.lock` states the owner, and it can come from a stranger together with a project.
- `mmmpm play` tells `mimium-cli` which plugins to load, with the option `--plugin-dir` ([mimium-rs#226](https://github.com/mimium-org/mimium-rs/pull/226)). mimium loads all plugins in this directory, so mmmpm creates one with links to exactly the plugins that the project uses and the user allowed. It is in the cache of mmmpm, because a directory in the project could contain other files from a stranger.
- Packages in local directories and git repositories can have plugins as well. mmmpm then uses the library for the system in the directory that their `mmmpm.toml` states.

### Publishing

`mmmpm publish` takes built plugin files. `mmmpm.toml` states the name of the library, its ABI, and a directory with the placeholder `{target}`:

```toml
[plugin]
name = "my_synth_plugin"
abi = "1"
dir = "target/{target}/release"
```

The file name follows from the name and the system, so mmmpm looks for the library of every system that it knows, and publishes those that exist. Authors do not have to list the systems. The release still has one artifact for each, as above. A forgotten system cannot be added later, so mmmpm prints the systems without a plugin, and stops at a directory with an unknown target.

Because a release is permanent, mmmpm checks that each file is a shared library for its `target`, and that it exports the functions that mimium needs in every plugin. It does not check the ABI identifier itself, which would need running the plugin. It does not matter where they were built: on the author's computers, by cross-compiling, or in any CI service. mmmpm and the registry do not depend on GitHub.

By default, authors sign and publish on their own computer:

1. Build the plugin for each system.
2. Collect the files, and run `mmmpm publish`. It signs the release, and sends everything to the registry in one request.

The key therefore does not have to be in CI. Publishing directly from CI can follow later, and needs a decision on how a CI service gets a key.

As one option, mmmpm provides a [template of a workflow for GitHub Actions](../../.github/workflows/build-plugin.yml), which builds the plugin on Linux, macOS and Windows and [stores the files](https://docs.github.com/en/actions/tutorials/store-and-share-data) for step 2. Authors then need neither these systems nor a cross-compiler. Its [runners are free for public repositories](https://docs.github.com/en/actions/reference/runners/github-hosted-runners).

Packages without native plugins need no build, only `mmmpm publish`.

## Alternatives

- **Users build plugins from source:** makes it easy to match the ABI, but every user needs Rust, and often C libraries. It can be added later for systems without a built plugin.
- **The registry builds plugins:** is easy for authors, and connects the file with its source. But the registry has to isolate code of strangers, and needs machines with macOS and Windows. [R-universe](https://ropensci.org/blog/2021/03/04/r-universe-buildsystem/) builds packages centrally, and leaves the work to GitHub Actions.
- **WebAssembly plugins:** one file runs on all systems, [in a sandbox](https://docs.wasmtime.dev/security.html), and could run in the browser. They cannot reach devices or windows without help of the host, and mimium has no interface for them yet. This is the better direction for plugins that only compute, and can become another `target`.

Prebuilt files selected by system are common: [ChuMP](https://mail.gewang.com/publish/files/2025-nime-chump.pdf) for ChucK, which also compares the API version, [deken](https://deken.readthedocs.io/latest/packaging/) for Pure Data, [wheels](https://packaging.python.org/en/latest/specifications/platform-compatibility-tags/) for Python, and [napi-rs](https://napi.rs/docs/deep-dive/release) for Node.js.

## Consequences

- When the ABI changes, every plugin needs a new build. A published version cannot get more files, so this also needs a new version of the package.
- All plugin files have to be ready before the release is published.
- A package runs only on the systems for which its author built the plugin, and authors often cannot test all of them.
- Users have to trust the author that a plugin file belongs to its source.
- Packages with native plugins do not run in the browser.
- The release format rejects unknown fields and kinds, so older clients cannot read releases with plugins. The fields should therefore be added before the registry opens to the public.
- The check of the ABI in mimium-rs has to exist before the first plugin is published.
