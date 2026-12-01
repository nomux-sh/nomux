//! A remote host with an SSH connection and no change: the client can look
//! at the host, and installs the binaries only when the caller asks.

use nomux_transport::ssh::{SshConnection, SshEnvironment, SshError, SshTarget};

use crate::bootstrap::{
    self, BinarySource, BootstrapStep, Installation, RemotePlatform, daemon_socket, probe,
};
use crate::host_probe::{HostProbe, NomuxOnHost};
use crate::ssh_host::SshHost;
use crate::{Client, ClientError, ClientKind, Host};

/// A remote host that the client reached through SSH. The host key is
/// trusted and the user is authenticated. Nothing was written on the host.
///
/// [`probe`](Self::probe) shows what the host has. [`install`](Self::install)
/// makes sure that the host has the binaries of this client, and gives the
/// [`Host`].
#[derive(Debug)]
pub struct PendingHost {
    target: SshTarget,
    environment: SshEnvironment,
    connection: SshConnection,
}

impl PendingHost {
    /// Connects to a remote host through SSH. `ssh_target` is `[user@]host`,
    /// `ssh://[user@]host[:port]` or a `Host` name of `~/.ssh/config`.
    /// `environment` gives the home directory with `~/.ssh`:
    /// [`SshEnvironment::of_process`] reads it from the process.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::UnknownHostKey`] or
    /// [`ClientError::ChangedHostKey`] if the host key is not trusted,
    /// [`ClientError::PermissionDenied`] if the host accepts no key of the
    /// user, [`ClientError::Connection`] if the host cannot be reached, and
    /// [`ClientError::Failed`] for each other reason.
    pub async fn connect(
        ssh_target: &str,
        environment: &SshEnvironment,
    ) -> Result<Self, ClientError> {
        let target: SshTarget = ssh_target.parse()?;
        let connection = SshConnection::connect(&target, environment).await?;
        Ok(Self {
            target,
            environment: environment.clone(),
            connection,
        })
    }

    /// Asks the host which nomux binaries it has, and for the version of
    /// its daemon. The host gets no file and no daemon starts. `kind` is the
    /// client kind that the daemon sees in the handshake.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Failed`] if the host has no POSIX shell and
    /// `uname`, and [`ClientError::Connection`] if the connection ended.
    pub async fn probe(&self, kind: ClientKind) -> Result<HostProbe, ClientError> {
        let found = probe(&self.connection).await?;
        let nomux = if found.labels.is_empty() {
            NomuxOnHost::Absent
        } else {
            NomuxOnHost::Installed {
                daemon_version: self
                    .daemon_version(&daemon_socket(&found.home), kind)
                    .await?,
                labels: found.labels,
            }
        };
        Ok(HostProbe {
            system: found.system,
            machine: found.machine,
            nomux,
        })
    }

    /// Makes sure that the host has the nomux binaries of the version of
    /// this client: if it has them, nothing changes. Otherwise the client
    /// gets them from `binaries` and writes them to `~/.nomux/bin` on the
    /// host. `progress` gets each step that can take time.
    ///
    /// The function starts no daemon: [`Host::client`] does.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Failed`] for a host that nomux does not
    /// support and for binaries that cannot be installed.
    pub async fn install(
        self,
        binaries: &BinarySource,
        progress: &(dyn Fn(BootstrapStep<'_>) + Send + Sync),
    ) -> Result<(Host, Installation), ClientError> {
        let installation =
            bootstrap::ensure_installed(&self.connection, binaries, progress).await?;
        let host = SshHost::new(
            self.target,
            self.environment,
            installation.clone(),
            false,
            self.connection,
        );
        Ok((Host::ssh(host), installation))
    }

    /// Uses the nomux that the host has in `~/.nomux/bin/<label>`, as it
    /// is. The host gets no binary and keeps its version. `label` is one of
    /// the labels that [`probe`](Self::probe) gave. The call starts the
    /// daemon of that installation if none runs, and does the handshake with
    /// the daemon. A daemon that runs is never replaced.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::IncompatibleInstallation`] with both versions
    /// if the daemon has no common protocol version with this client,
    /// [`ClientError::Failed`] if the host has no installation with this
    /// label, and the errors of [`Host::client`] for each other reason.
    pub async fn use_installed(self, label: &str, kind: ClientKind) -> Result<Host, ClientError> {
        let found = probe(&self.connection).await?;
        if !found.has_installation(label) {
            return Err(ClientError::Failed(format!(
                "the host has no nomux {label} in ~/.nomux/bin"
            )));
        }
        let platform = RemotePlatform::from_uname(&found.system, &found.machine)?;
        let installation = Installation {
            target: platform.target.to_owned(),
            daemon_socket: daemon_socket(&found.home),
            installed_now: false,
            system: found.system,
            machine: found.machine,
            label: label.to_owned(),
        };
        let host = Host::ssh(SshHost::new(
            self.target,
            self.environment,
            installation,
            true,
            self.connection,
        ));
        host.client(kind).await?;
        Ok(host)
    }

    async fn daemon_version(
        &self,
        socket: &str,
        kind: ClientKind,
    ) -> Result<Option<String>, ClientError> {
        let stream = match self.connection.open_unix_socket(socket).await {
            Ok(stream) => stream,
            Err(SshError::SocketUnavailable | SshError::ForwardingRefused) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        match Client::on(stream, kind).await {
            Ok(mut client) => Ok(Some(client.host_info().await?.daemon_version)),
            Err(ClientError::VersionIncompatible(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }
}
