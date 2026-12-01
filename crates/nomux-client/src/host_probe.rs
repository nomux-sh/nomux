//! What a remote host has of nomux, found without a change on the host.

/// What a probe found on a remote host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostProbe {
    /// The operating system of the host, as `uname -s` gives it.
    pub system: String,
    /// The processor of the host, as `uname -m` gives it.
    pub machine: String,
    /// The nomux binaries of the host.
    pub nomux: NomuxOnHost,
}

/// The nomux binaries on a remote host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NomuxOnHost {
    /// No directory of `~/.nomux/bin` has the three binaries.
    Absent,
    /// At least one directory of `~/.nomux/bin` has the three binaries.
    Installed {
        /// The names of these directories, in the sequence of their names:
        /// each is a version, and a checksum if the binaries are not from a
        /// release. [`BinarySource::label`](crate::BinarySource::label)
        /// gives the label of the binaries of this client.
        labels: Vec<String>,
        /// The version of the daemon that runs on the host. `None` if no
        /// daemon runs, or if its protocol has no common version with this
        /// client.
        daemon_version: Option<String>,
    },
}

impl NomuxOnHost {
    /// Returns `true` if the host has the binaries with the label `label`.
    #[must_use]
    pub fn has_label(&self, label: &str) -> bool {
        match self {
            Self::Absent => false,
            Self::Installed { labels, .. } => labels.iter().any(|installed| installed == label),
        }
    }
}
