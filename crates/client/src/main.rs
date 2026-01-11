//! mmmpm CLI client

mod add;
mod init;

use add::handle_add;
use clap::{Parser, Subcommand};
use init::handle_init;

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
    },
    /// Install a package
    Install {
        /// Work reference
        work_ref: String,
        /// Version requirement
        #[arg(short, long)]
        version: Option<String>,
        /// Registry URL
        #[arg(short, long)]
        registry: Option<String>,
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
async fn main() {
    let cli = Cli::parse();

    match cli.command {
        Commands::Init { name } => {
            if let Err(e) = handle_init(&name) {
                eprintln!("Error: {e}");
                std::process::exit(1);
            }
        }
        Commands::Add {
            package_name,
            semver,
        } => {
            if let Err(e) = handle_add(&package_name, semver.as_deref()).await {
                eprintln!("Error: {e}");
                std::process::exit(1);
            }
        }
        Commands::Install {
            work_ref,
            version,
            registry,
        } => {
            println!("Installing work: {}", work_ref);
            if let Some(ver) = version {
                println!("  Version: {}", ver);
            }
            if let Some(reg) = registry {
                println!("  Registry: {}", reg);
            }
        }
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
}
