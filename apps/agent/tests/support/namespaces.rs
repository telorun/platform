//! A script in a network and a mount namespace of its own, as their root.

use std::os::unix::fs::MetadataExt;
use std::process::Command;

/// Runs `script` there. Root keeps being the machine's: in a user namespace it would have no right to files of
/// other users any more, which the test's own program may be beneath.
pub fn in_namespaces(script: &str) -> Command {
    let mut command = Command::new("unshare");
    if std::fs::metadata("/proc/self").unwrap().uid() != 0 {
        command.args(["--user", "--map-root-user"]);
    }
    command.args(["--net", "--mount", "sh", "-c", script]);
    command
}
