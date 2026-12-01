//! Finds a nomux binary that is installed together with the binary that runs.

use std::env;
use std::path::PathBuf;

/// The file `name` in the directory of the binary that runs, if it exists.
///
/// A release puts `nomux`, `nomuxd` and `nomux-holder` into one directory.
#[must_use]
pub fn installed_companion(name: &str) -> Option<PathBuf> {
    let executable = env::current_exe().ok()?;
    Some(executable.parent()?.join(name)).filter(|path| path.is_file())
}

/// The path of the nomux binary `name`: the file of `installed_companion`.
/// If there is no such file, it gives `name` without a directory, and the
/// operating system looks for it in `PATH`.
#[must_use]
pub fn companion_binary(name: &str) -> PathBuf {
    installed_companion(name).unwrap_or_else(|| PathBuf::from(name))
}
