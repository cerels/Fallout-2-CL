//! The launcher's one diagnostics channel: non-fatal problems the player doesn't need a
//! dialog for (a schema typo, a sibling campaign that couldn't be synced) go to stderr, which
//! is visible when the launcher is started from a terminal. Kept to a single function so
//! nothing else in the codebase prints directly (`clippy::print_stderr` enforces that).

use std::fmt::Arguments;

/// Report a non-fatal problem, e.g. `log::warning(format_args!("couldn't read {rel}: {e}"))`.
pub fn warning(message: Arguments) {
    #[expect(clippy::print_stderr, reason = "this function is the launcher's sanctioned stderr channel")]
    {
        eprintln!("{message}");
    }
}
