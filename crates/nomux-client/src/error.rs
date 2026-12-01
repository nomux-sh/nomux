//! Why a connection or a request failed.

use std::error::Error;
use std::fmt;
use std::io;
use std::path::PathBuf;

use nomux_core::configuration::ConfigurationError;
use nomux_proto::wire::v1 as wire;
use nomux_transport::ssh::SshError;

use crate::Session;
use crate::extension::ExtensionCallError;

/// A connection to the daemon or a request did not succeed.
#[derive(Debug)]
pub enum ClientError {
    /// No daemon listens on the socket.
    DaemonNotRunning,
    /// The daemon cannot start.
    DaemonStart(io::Error),
    /// The connection failed, or the daemon sent something that is not a
    /// valid reply.
    Connection(io::Error),
    /// The client and the daemon have no common protocol version.
    VersionIncompatible(String),
    /// The nomux that is installed on the host cannot work with this
    /// client, and the client keeps the installation as it is.
    IncompatibleInstallation {
        /// The label of the installation that was chosen: its version.
        installed: String,
        /// The version of this client.
        client: String,
        /// The protocol versions of both sides, as the daemon of the host
        /// answered them.
        detail: String,
    },
    /// The user does not have permission.
    PermissionDenied(String),
    /// The item that the request names does not exist.
    NotFound(String),
    /// The operation did not complete in the permitted time.
    Timeout(String),
    /// The daemon did not do the request for a different reason.
    Failed(String),
    /// A method of an extension answered a call with an error.
    ExtensionAnswered(ExtensionCallError),
    /// No file of known hosts has a key for the host. The caller can show
    /// the fingerprint and, after the user agreed, call
    /// [`accept_host_key`](crate::accept_host_key).
    UnknownHostKey {
        /// The host as the files of known hosts name it.
        host: String,
        /// The key type, for example `ssh-ed25519`.
        key_type: String,
        /// The SHA-256 fingerprint of the key that the host sent.
        fingerprint: String,
        /// The OpenSSH command that shows the key and adds it.
        accept_command: String,
    },
    /// A file of known hosts has a different key for the host. No call of
    /// this library accepts the new key.
    ChangedHostKey {
        /// The host as the files of known hosts name it.
        host: String,
        /// The key type.
        key_type: String,
        /// The SHA-256 fingerprint of the key that the host sent.
        fingerprint: String,
        /// The file with the different key.
        file: PathBuf,
        /// The line of the file.
        line: usize,
    },
    /// The target names more than one session: the identifier or the name
    /// of each candidate starts with it.
    AmbiguousTarget {
        /// The text that the user gave.
        target: String,
        /// The sessions that the target can name.
        candidates: Vec<Session>,
    },
}

impl ClientError {
    /// The error for a reply that the protocol does not permit.
    pub(crate) fn invalid_reply(message: &'static str) -> Self {
        Self::Connection(io::Error::new(io::ErrorKind::InvalidData, message))
    }

    /// Returns `true` if the connection ended or cannot be made now. A new
    /// attempt can succeed then.
    pub(crate) fn is_connection_loss(&self) -> bool {
        matches!(self, Self::Connection(error) if error.kind() != io::ErrorKind::InvalidData)
    }
}

impl From<SshError> for ClientError {
    fn from(error: SshError) -> Self {
        match error {
            SshError::SocketUnavailable => Self::DaemonNotRunning,
            SshError::Authentication { .. } => Self::PermissionDenied(error.to_string()),
            SshError::UnknownHostKey {
                host,
                key_type,
                fingerprint,
                accept_command,
            } => Self::UnknownHostKey {
                host,
                key_type,
                fingerprint,
                accept_command,
            },
            SshError::ChangedHostKey {
                host,
                key_type,
                fingerprint,
                file,
                line,
            } => Self::ChangedHostKey {
                host,
                key_type,
                fingerprint,
                file,
                line,
            },
            error if error.is_connection_failure() => {
                Self::Connection(io::Error::new(io::ErrorKind::NotConnected, error))
            }
            error => Self::Failed(error.to_string()),
        }
    }
}

impl From<ConfigurationError> for ClientError {
    fn from(error: ConfigurationError) -> Self {
        Self::Failed(error.to_string())
    }
}

impl From<wire::Error> for ClientError {
    fn from(error: wire::Error) -> Self {
        let message = error.message;
        match wire::ErrorCode::try_from(error.code) {
            Ok(wire::ErrorCode::NotFound) => Self::NotFound(message),
            Ok(wire::ErrorCode::Timeout) => Self::Timeout(message),
            Ok(wire::ErrorCode::PermissionDenied) => Self::PermissionDenied(message),
            Ok(wire::ErrorCode::VersionIncompatible) => Self::VersionIncompatible(message),
            // A code from a later protocol version is an error without a
            // more exact reason.
            Ok(wire::ErrorCode::Failed | wire::ErrorCode::Unspecified) | Err(_) => {
                Self::Failed(message)
            }
        }
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DaemonNotRunning => formatter.write_str("the daemon does not run"),
            Self::DaemonStart(error) => write!(formatter, "the daemon cannot start: {error}"),
            Self::Connection(error) => {
                write!(formatter, "the connection to the daemon failed: {error}")
            }
            Self::VersionIncompatible(message)
            | Self::PermissionDenied(message)
            | Self::NotFound(message)
            | Self::Timeout(message)
            | Self::Failed(message) => formatter.write_str(message),
            Self::IncompatibleInstallation {
                installed,
                client,
                detail,
            } => write!(
                formatter,
                "nomux {installed} on the host does not work with nomux {client}, and the \
                 installation stays as it is: {detail}"
            ),
            Self::ExtensionAnswered(error) => error.fmt(formatter),
            Self::UnknownHostKey {
                host,
                key_type,
                fingerprint,
                accept_command,
            } => SshError::UnknownHostKey {
                host: host.clone(),
                key_type: key_type.clone(),
                fingerprint: fingerprint.clone(),
                accept_command: accept_command.clone(),
            }
            .fmt(formatter),
            Self::ChangedHostKey {
                host,
                key_type,
                fingerprint,
                file,
                line,
            } => SshError::ChangedHostKey {
                host: host.clone(),
                key_type: key_type.clone(),
                fingerprint: fingerprint.clone(),
                file: file.clone(),
                line: *line,
            }
            .fmt(formatter),
            Self::AmbiguousTarget { target, candidates } => {
                write!(
                    formatter,
                    "{target} can be more than one session. Give more of the identifier or of \
                     the name of one of them:"
                )?;
                let name_width = candidates
                    .iter()
                    .map(|session| session.name.as_deref().map_or(1, str::len))
                    .max()
                    .unwrap_or(0);
                for session in candidates {
                    let name = session.name.as_deref().unwrap_or("-");
                    let line = format!(
                        "  {}  {name:<name_width$}  {}",
                        session.id,
                        session.command.join(" ")
                    );
                    write!(formatter, "\n{}", line.trim_end())?;
                }
                Ok(())
            }
        }
    }
}

impl Error for ClientError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::DaemonStart(error) | Self::Connection(error) => Some(error),
            _ => None,
        }
    }
}
