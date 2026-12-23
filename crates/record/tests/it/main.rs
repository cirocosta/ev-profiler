//! Recording and exporting, with scripts in the place of the tools.
#![cfg(unix)]

mod record;
#[cfg(target_os = "macos")]
mod xctrace;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

/// Make the file at `path` a shell script that can be run. Another
/// process writes it: were it open for writing in this one, a process
/// that another test starts just then would have it open too, and a
/// file that is open for writing cannot be run (`ETXTBSY`).
fn executable(path: &Path, script: &str) {
    let status = Command::new("/bin/sh")
        .args(["-c", r#"printf '#!/bin/sh\n%s\n' "$2" > "$1""#, "sh"])
        .args([path.as_os_str(), script.as_ref()])
        .status()
        .unwrap();
    assert!(status.success());
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}
