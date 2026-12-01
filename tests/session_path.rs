//! The `nomux` program in a session: the holder adds the directory of its
//! installation to the end of `PATH` when `PATH` has no `nomux`, and gives
//! `NOMUX_BIN`. See `docs/holder.md`, "Environment of the command".

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use nomux_end_to_end::{Sandbox, binary, wait_for};

/// The directories with the programs of the script, and no `nomux`.
const SYSTEM_PATH: &str = "/usr/bin:/bin";

/// Runs `script` in a session of `sandbox` and gives the lines that it wrote
/// to its output file, when it wrote `done`.
fn run_in_session(sandbox: &Sandbox, script: &str) -> String {
    let output = sandbox.home().join("output");
    let script = format!(
        "{{ {script}; echo done; }} > {out}; exec sleep 300",
        out = output.display()
    );
    let _ = sandbox.nomux_ok(&["new", "--quiet", "--", "sh", "-c", &script]);
    wait_for("the script of the session ends", || {
        fs::read_to_string(&output)
            .ok()
            .filter(|text| text.ends_with("done\n"))
    })
}

#[test]
fn a_session_without_nomux_in_its_path_finds_the_nomux_of_the_installation() {
    let mut sandbox = Sandbox::new();
    sandbox.set_variable("PATH", SYSTEM_PATH);
    let output = run_in_session(
        &sandbox,
        "nomux status set working; echo status=$?; echo bin=$NOMUX_BIN; echo path=$PATH",
    );

    let nomux = fs::canonicalize(binary("nomux")).unwrap();
    let directory = nomux.parent().unwrap();
    assert!(output.contains("status=0\n"), "{output}");
    assert!(
        output.contains(&format!("bin={}\n", nomux.display())),
        "{output}"
    );
    assert!(
        output.contains(&format!("path={SYSTEM_PATH}:{}\n", directory.display())),
        "{output}"
    );
}

#[test]
fn an_installed_nomux_stays_the_first_in_the_path_of_a_session() {
    let mut sandbox = Sandbox::new();
    let installed: PathBuf = sandbox.home().join("installed");
    fs::create_dir(&installed).unwrap();
    symlink(binary("nomux"), installed.join("nomux")).unwrap();
    let path = format!("{}:{SYSTEM_PATH}", installed.display());
    sandbox.set_variable("PATH", &path);
    let output = run_in_session(&sandbox, "echo found=$(command -v nomux); echo path=$PATH");

    assert!(
        output.contains(&format!("found={}\n", installed.join("nomux").display())),
        "{output}"
    );
    assert!(output.contains(&format!("path={path}\n")), "{output}");
}
