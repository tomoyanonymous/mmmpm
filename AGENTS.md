## Best practices of writing Rust

- Use iterator and functional method chains as possible. Try to use `.map()` instead using for loops, even if there' will be some cloning cost on iteration.
- Avoid using mutable variable as possible, even if it is local temporary variable.

- Use `cargo fmt` before commiting.
- Fix small warnings by utilizing `cargo clippy`.
- Write documentation comments `///`  for public API and `//!` the top of the file as possible.
- Write comments in English even if you asked in different languages.
- Do not use much emoji in the comments.
- Do not write too much comments when the behavior is apprent from the code.
- You should use `debug_assert!` instead `assert!` for debugging purpose
