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

/// Text for the terminal in which characters that could hide or reorder other text are escaped
///
/// Paths and URLs of packages can contain such characters, and must not forge a question.
pub fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            let is_invisible = matches!(c,
                '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}');
            if c.is_control() || is_invisible {
                c.escape_unicode().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invisible_characters_are_escaped() {
        assert_eq!(printable("/home/音/my synth"), "/home/音/my synth");
        assert_eq!(
            printable("a\u{1b}[2K\r\nb\u{202e}"),
            r"a\u{1b}[2K\u{d}\u{a}b\u{202e}"
        );
    }
}
