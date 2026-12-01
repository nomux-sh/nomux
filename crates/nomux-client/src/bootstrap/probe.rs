//! The first command on a remote host: what the host is and which
//! installations of the binaries it has. The command writes nothing.

use nomux_transport::ssh::SshConnection;

use super::{remote_shell, script_failed};
use crate::ClientError;

/// The line before the answers. The login shell of the user can write
/// text before it, for example from a start file.
const MARKER: &str = "nomux-probe";

/// What the probe found on the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Probe {
    /// The output of `uname -s`.
    pub(crate) system: String,
    /// The output of `uname -m`.
    pub(crate) machine: String,
    /// The home directory of the user on the host.
    pub(crate) home: String,
    /// The labels of the directories of `~/.nomux/bin` that have the three
    /// binaries, in the sequence of their names.
    pub(crate) labels: Vec<String>,
}

impl Probe {
    /// `true` if `~/.nomux/bin/<label>` has the three binaries.
    pub(crate) fn has_installation(&self, label: &str) -> bool {
        self.labels.iter().any(|installed| installed == label)
    }
}

/// Asks the host for its operating system, its processor, the home
/// directory of the user and the installations of the binaries.
pub(crate) async fn probe(connection: &SshConnection) -> Result<Probe, ClientError> {
    let script = format!(
        "echo {MARKER}; uname -s; uname -m; printf \"%s\\n\" \"$HOME\"; \
         for d in \"$HOME\"/.nomux/bin/*/; do \
         if [ -x \"$d/nomux\" ] && [ -x \"$d/nomuxd\" ] && [ -x \"$d/nomux-holder\" ]; \
         then d=${{d%/}}; echo \"${{d##*/}}\"; fi; done"
    );
    let output = connection.run(&remote_shell(&script), &[]).await?;
    if !output.succeeded() {
        return Err(script_failed("the probe of the host", &output));
    }
    parse(&String::from_utf8_lossy(&output.stdout)).ok_or_else(|| {
        ClientError::Failed(
            "the host did not answer the probe: `uname` and a POSIX shell (`sh`) are necessary \
             on the host"
                .to_owned(),
        )
    })
}

fn parse(output: &str) -> Option<Probe> {
    let mut lines = output.lines().skip_while(|line| *line != MARKER).skip(1);
    let mut answer = || lines.next().filter(|line| !line.is_empty());
    let system = answer()?.to_owned();
    let machine = answer()?.to_owned();
    let home = answer()?.to_owned();
    Some(Probe {
        system,
        machine,
        home,
        labels: lines
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_of_a_start_file_before_the_answers_is_ignored() {
        let probe = parse(
            "Welcome to vps!\nLinux\nnomux-probe\nLinux\nx86_64\n/home/deploy\n0.6.0\n0.5.0-1a2b\n",
        );

        assert_eq!(
            probe,
            Some(Probe {
                system: "Linux".to_owned(),
                machine: "x86_64".to_owned(),
                home: "/home/deploy".to_owned(),
                labels: vec!["0.6.0".to_owned(), "0.5.0-1a2b".to_owned()],
            })
        );
    }

    #[test]
    fn an_answer_that_is_not_complete_is_no_probe() {
        assert_eq!(parse("nomux-probe\nLinux\nx86_64\n"), None);
        assert_eq!(parse("Linux\nx86_64\n/home/deploy\n"), None);
        assert_eq!(parse("nomux-probe\nLinux\nx86_64\n\n0.6.0\n"), None);
    }
}
