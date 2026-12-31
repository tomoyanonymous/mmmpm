//! mmmpm CLI client

use clap::{Parser, Subcommand};
use mmmpm_client::add::{handle_add, handle_add_git, handle_add_path, AddError};
use mmmpm_client::error::error_chain;
use mmmpm_client::init::{handle_init, InitError};
use mmmpm_client::install::{handle_install, InstallError};
use mmmpm_client::key::{
    handle_key_forget, handle_key_new, handle_key_remember, handle_key_show, KeyError,
};
use mmmpm_client::mimium_install::{
    handle_mimium_install, is_mimium_proxy, run_mimium_proxy, MimiumInstallError,
};
use mmmpm_client::owner::{
    handle_key_add, handle_key_list, handle_key_remove, handle_key_rotate, OwnerError,
};
use mmmpm_client::play::{handle_play, PlayError};
use mmmpm_client::publish::{handle_publish, PublishError};
use mmmpm_client::update::{handle_update, UpdateError};
use mmmpm_client::yank::{handle_request_reset, handle_yank, YankError};
use mmmpm_common::crypto::PublicKey;
use mmmpm_common::{GitDependency, GitReferenceError};
use semver::Version;
use std::env;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use thiserror::Error;

/// Failure of a command
#[derive(Debug, Error)]
enum CommandError {
    #[error(transparent)]
    Init(#[from] InitError),
    #[error(transparent)]
    Add(#[from] AddError),
    #[error(transparent)]
    Install(#[from] InstallError),
    #[error(transparent)]
    Update(#[from] UpdateError),
    #[error(transparent)]
    Yank(#[from] YankError),
    #[error(transparent)]
    Play(#[from] PlayError),
    #[error(transparent)]
    MimiumInstall(#[from] MimiumInstallError),
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error(transparent)]
    Owner(#[from] OwnerError),
    #[error(transparent)]
    Publish(#[from] PublishError),
    #[error(transparent)]
    GitReference(#[from] GitReferenceError),
}

#[derive(Parser)]
#[command(name = "mmmpm", version)]
#[command(about = "Music Package Manager for mimium", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize a new package
    Init {
        /// Package name
        name: String,
    },
    /// Add a dependency to the package
    Add {
        /// Package name to add
        package_name: String,
        /// Version requirement (e.g., "^1.0.0", ">=2.0")
        #[arg(value_name = "SEMVER_REQ")]
        semver: Option<String>,
        /// Use the package in this local directory
        #[arg(long, conflicts_with = "semver")]
        path: Option<PathBuf>,
        /// Use the package at the root of this git repository
        #[arg(long, value_name = "URL", conflicts_with_all = ["semver", "path"])]
        git: Option<String>,
        /// Tag in the git repository
        #[arg(long, requires = "git")]
        tag: Option<String>,
        /// Full commit hash in the git repository
        #[arg(long, requires = "git")]
        rev: Option<String>,
        /// Registry URL, for a project that does not use a registry yet
        #[arg(short, long, conflicts_with_all = ["path", "git"])]
        registry: Option<String>,
        /// Allow the native plugins of the packages, which run with all your rights
        #[arg(long)]
        allow_plugins: bool,
    },
    /// Install the dependencies of the current project
    Install {
        /// Registry URL, for a project that does not use a registry yet
        #[arg(short, long)]
        registry: Option<String>,
        /// Allow the native plugins of the packages, which run with all your rights
        #[arg(long)]
        allow_plugins: bool,
    },
    /// Update the dependencies within the requirements in mmmpm.toml
    Update {
        /// Packages to update, instead of all
        names: Vec<String>,
        /// Allow the native plugins of the packages, which run with all your rights
        #[arg(long)]
        allow_plugins: bool,
    },
    /// Install the dependencies and play the current project with mimium
    Play {
        /// File to play instead of the entry file of the project
        file: Option<PathBuf>,
        /// Allow the native plugins of the packages, which run with all your rights
        #[arg(long)]
        allow_plugins: bool,
        /// Arguments passed to mimium-cli
        #[arg(last = true)]
        mimium_args: Vec<OsString>,
    },
    /// Sign the current package and publish it in a registry
    Publish {
        /// Registry URL
        #[arg(short, long)]
        registry: Option<String>,
        /// Only check the package and list its files
        #[arg(long)]
        dry_run: bool,
    },
    /// Manage the installation of mimium
    Mimium {
        #[command(subcommand)]
        command: MimiumCommands,
    },
    /// Withdraw a published version, so that no project newly selects it
    Yank {
        /// Package name
        package_name: String,
        /// Version to withdraw
        version: Version,
        /// Allow the version again
        #[arg(long)]
        undo: bool,
        /// Registry URL
        #[arg(short, long)]
        registry: Option<String>,
    },
    /// Manage the key that signs your packages
    Key {
        #[command(subcommand)]
        command: KeyCommands,
    },
}

#[derive(Subcommand)]
enum MimiumCommands {
    /// Install a release of mimium, and use it for mimium-cli and for playing projects
    Install {
        /// Version of mimium, instead of the newest one
        version: Option<Version>,
    },
}

#[derive(Subcommand)]
enum KeyCommands {
    /// Create a key
    New {
        /// Store the key unencrypted
        #[arg(long)]
        no_passphrase: bool,
    },
    /// Print the public key
    Show,
    /// Keep the passphrase in the keychain of the operating system
    Remember,
    /// Remove the passphrase from the keychain of the operating system
    Forget,
    /// Print the keys that can publish a package
    List {
        /// Package name
        package_name: String,
        /// Registry URL
        #[arg(short, long)]
        registry: Option<String>,
    },
    /// Let another key publish a package too, for example the one of another author
    Add {
        /// Package name
        package_name: String,
        /// Public key, as printed by 'mmmpm key show'
        key: PublicKey,
        /// Registry URL
        #[arg(short, long)]
        registry: Option<String>,
    },
    /// Remove a key of another person or computer from a package
    Remove {
        /// Package name
        package_name: String,
        /// Public key, as printed by 'mmmpm key list'
        key: PublicKey,
        /// Registry URL
        #[arg(short, long)]
        registry: Option<String>,
    },
    /// Replace your key by a new one
    Rotate {
        /// Names of all packages that belong to the key
        #[arg(required = true)]
        package_names: Vec<String>,
        /// Replace the key in this file by your current key, instead of creating a new one
        #[arg(long, value_name = "FILE", conflicts_with = "no_passphrase")]
        from: Option<PathBuf>,
        /// Store the new key unencrypted
        #[arg(long)]
        no_passphrase: bool,
        /// Registry URL
        #[arg(short, long)]
        registry: Option<String>,
    },
    /// Print a request for a name whose keys are lost, for the operator of the registry
    RequestReset {
        /// Package name
        package_name: String,
        /// Registry URL
        #[arg(short, long)]
        registry: Option<String>,
    },
}

fn main() -> ExitCode {
    if is_mimium_proxy(env::args_os().next()) {
        return run_mimium_proxy(env::args_os().skip(1)).unwrap_or_else(|error| {
            eprintln!("Error: {}", error_chain(&error));
            ExitCode::FAILURE
        });
    }
    run_command()
}

#[tokio::main]
async fn run_command() -> ExitCode {
    run(Cli::parse().command).await.unwrap_or_else(|error| {
        eprintln!("Error: {}", error_chain(&error));
        ExitCode::FAILURE
    })
}

async fn run(command: Commands) -> Result<ExitCode, CommandError> {
    match command {
        Commands::Init { name } => handle_init(&name)?,
        Commands::Add {
            package_name,
            semver,
            path,
            git,
            tag,
            rev,
            registry,
            allow_plugins,
        } => match (path, git) {
            (Some(path), _) => handle_add_path(&package_name, &path, allow_plugins).await?,
            (None, Some(git)) => {
                let dependency = GitDependency {
                    git,
                    tag,
                    rev,
                    version: None,
                };
                let reference = dependency.reference()?;
                handle_add_git(&package_name, &dependency.git, &reference, allow_plugins).await?
            }
            (None, None) => {
                handle_add(
                    &package_name,
                    semver.as_deref(),
                    registry.as_deref(),
                    allow_plugins,
                )
                .await?
            }
        },
        Commands::Install {
            registry,
            allow_plugins,
        } => handle_install(registry.as_deref(), allow_plugins).await?,
        Commands::Update {
            names,
            allow_plugins,
        } => handle_update(&names, allow_plugins).await?,
        Commands::Play {
            file,
            allow_plugins,
            mimium_args,
        } => {
            let status = handle_play(file.as_deref(), &mimium_args, allow_plugins).await?;
            let code = status.code().and_then(|code| u8::try_from(code).ok());
            return Ok(code.map_or(ExitCode::FAILURE, ExitCode::from));
        }
        Commands::Publish { registry, dry_run } => {
            handle_publish(registry.as_deref(), dry_run).await?
        }
        Commands::Mimium { command } => match command {
            MimiumCommands::Install { version } => handle_mimium_install(version).await?,
        },
        Commands::Yank {
            package_name,
            version,
            undo,
            registry,
        } => handle_yank(&package_name, &version, undo, registry.as_deref()).await?,
        Commands::Key { command } => match command {
            KeyCommands::New { no_passphrase } => handle_key_new(no_passphrase)?,
            KeyCommands::Show => handle_key_show()?,
            KeyCommands::Remember => handle_key_remember()?,
            KeyCommands::Forget => handle_key_forget()?,
            KeyCommands::List {
                package_name,
                registry,
            } => handle_key_list(&package_name, registry.as_deref()).await?,
            KeyCommands::Add {
                package_name,
                key,
                registry,
            } => handle_key_add(&package_name, &key, registry.as_deref()).await?,
            KeyCommands::Remove {
                package_name,
                key,
                registry,
            } => handle_key_remove(&package_name, &key, registry.as_deref()).await?,
            KeyCommands::Rotate {
                package_names,
                from,
                no_passphrase,
                registry,
            } => {
                handle_key_rotate(
                    &package_names,
                    from.as_deref(),
                    no_passphrase,
                    registry.as_deref(),
                )
                .await?
            }
            KeyCommands::RequestReset {
                package_name,
                registry,
            } => handle_request_reset(&package_name, registry.as_deref()).await?,
        },
    }
    Ok(ExitCode::SUCCESS)
}
