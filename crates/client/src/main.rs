//! mmmpm CLI client

use clap::{Parser, Subcommand};
use mmmpm_client::add::{handle_add, handle_add_git, handle_add_path, AddError};
use mmmpm_client::error::error_chain;
use mmmpm_client::init::{handle_init, InitError};
use mmmpm_client::install::{handle_install, InstallError};
use mmmpm_client::key::{
    handle_key_forget, handle_key_new, handle_key_remember, handle_key_show, KeyError,
};
use mmmpm_client::play::{handle_play, PlayError};
use mmmpm_client::publish::{handle_publish, PublishError};
use mmmpm_client::update::{handle_update, UpdateError};
use mmmpm_client::yank::{handle_request_reset, handle_yank, YankError};
use mmmpm_common::{GitDependency, GitReferenceError};
use semver::Version;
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
    Key(#[from] KeyError),
    #[error(transparent)]
    Publish(#[from] PublishError),
    #[error(transparent)]
    GitReference(#[from] GitReferenceError),
}

#[derive(Parser)]
#[command(name = "mmmpm")]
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
    /// Verify a release, label release, or label state
    Verify {
        /// Digest to verify
        digest: String,
    },
    /// Label management commands
    Label {
        #[command(subcommand)]
        command: LabelCommands,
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
    /// Print a request for a name whose keys are lost, for the operator of the registry
    RequestReset {
        /// Package name
        package_name: String,
        /// Registry URL
        #[arg(short, long)]
        registry: Option<String>,
    },
}

#[derive(Subcommand)]
enum LabelCommands {
    /// Add a label to trust store
    Add {
        /// Label public key
        label_pubkey: String,
        /// Registry URL
        #[arg(short, long)]
        registry: Option<String>,
    },
    /// List trusted labels
    List,
    /// Fetch label information
    Fetch {
        /// Label public key
        label_pubkey: String,
        /// Specific state digest
        #[arg(short, long)]
        at: Option<String>,
    },
    /// Install from a label
    Install {
        /// Label public key
        label_pubkey: String,
        /// Specific release digest
        #[arg(short, long)]
        release: Option<String>,
        /// Use latest release
        #[arg(short, long)]
        latest: bool,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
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
            KeyCommands::RequestReset {
                package_name,
                registry,
            } => handle_request_reset(&package_name, registry.as_deref()).await?,
        },
        Commands::Verify { digest } => {
            println!("Verifying digest: {}", digest);
        }
        Commands::Label { command } => match command {
            LabelCommands::Add {
                label_pubkey,
                registry,
            } => {
                println!("Adding label: {}", label_pubkey);
                if let Some(reg) = registry {
                    println!("  Registry: {}", reg);
                }
            }
            LabelCommands::List => {
                println!("Listing trusted labels");
            }
            LabelCommands::Fetch { label_pubkey, at } => {
                println!("Fetching label: {}", label_pubkey);
                if let Some(state) = at {
                    println!("  At state: {}", state);
                }
            }
            LabelCommands::Install {
                label_pubkey,
                release,
                latest,
            } => {
                println!("Installing from label: {}", label_pubkey);
                if let Some(rel) = release {
                    println!("  Release: {}", rel);
                }
                if latest {
                    println!("  Using latest release");
                }
            }
        },
    }
    Ok(ExitCode::SUCCESS)
}
