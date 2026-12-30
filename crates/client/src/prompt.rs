//! Questions in the terminal

use std::io::{self, IsTerminal, Write};

/// Whether there is somebody who can answer a question
pub fn can_ask() -> bool {
    io::stdin().is_terminal()
}

/// Ask a question. Everything but a clear yes is a no.
pub fn confirm(question: &str) -> io::Result<bool> {
    print!("{question} [y/N] ");
    io::stdout().flush()?;
    let answer = io::stdin().lines().next().transpose()?.unwrap_or_default();
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}
