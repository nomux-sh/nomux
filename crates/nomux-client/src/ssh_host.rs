//! A remote host: one SSH connection, on which each connection to the
//! daemon is a channel, and the start of the daemon on the host.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use nomux_transport::EnvelopeStream;
use nomux_transport::ssh::{SshConnection, SshEnvironment, SshError, SshTarget};
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep};

use crate::bootstrap::{self, Installation, remote_shell};
use crate::extension_archive::ExtensionArchive;
use crate::{Client, ClientError, ClientKind};

/// The longest time from the start of the daemon to its first answer.
const START_TIMEOUT: Duration = Duration::from_secs(5);
/// A daemon that replaces a daemon waits until that daemon answered its
/// requests and stopped.
const REPLACE_TIMEOUT: Duration = Duration::from_secs(20);
const CONNECT_INTERVAL: Duration = Duration::from_millis(50);

/// The start of a daemon that a client waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DaemonStart {
    /// No daemon ran.
    New,
    /// A daemon without a common protocol version ran. It stops during
    /// the wait.
    Replacement,
}

/// A remote host that has the nomux binaries.
#[derive(Debug)]
pub(crate) struct SshHost {
    target: SshTarget,
    environment: SshEnvironment,
    installation: Installation,
    /// `true` if the client must use the installation as it is: a daemon
    /// without a common protocol version is an error, not a replacement.
    keep_installed: bool,
    /// The SSH connection. One task at a time connects again, thus a host
    /// that does not answer gets one connection attempt at a time.
    connection: Mutex<Arc<SshConnection>>,
}

impl SshHost {
    pub(crate) fn new(
        target: SshTarget,
        environment: SshEnvironment,
        installation: Installation,
        keep_installed: bool,
        connection: SshConnection,
    ) -> Self {
        Self {
            target,
            environment,
            installation,
            keep_installed,
            connection: Mutex::new(Arc::new(connection)),
        }
    }

    pub(crate) async fn running_client(
        &self,
        kind: ClientKind,
    ) -> Result<Option<Client>, ClientError> {
        match self.open().await? {
            Some(stream) => Client::on(stream, kind).await.map(Some),
            None => Ok(None),
        }
    }

    pub(crate) async fn client(&self, kind: ClientKind) -> Result<Client, ClientError> {
        self.client_of_policy(kind)
            .await
            .map_err(|error| self.keep_error(error))
    }

    /// The error for an installation that the client keeps: a daemon
    /// without a common protocol version names the two versions.
    fn keep_error(&self, error: ClientError) -> ClientError {
        match error {
            ClientError::VersionIncompatible(detail) if self.keep_installed => {
                ClientError::IncompatibleInstallation {
                    installed: self.installation.label.clone(),
                    client: bootstrap::VERSION.to_owned(),
                    detail,
                }
            }
            error => error,
        }
    }

    async fn client_of_policy(&self, kind: ClientKind) -> Result<Client, ClientError> {
        match self.running_client(kind).await {
            Ok(Some(client)) => Ok(client),
            Ok(None) => {
                self.start_daemon("--detach").await?;
                self.wait_for_daemon(kind, DaemonStart::New).await
            }
            Err(ClientError::VersionIncompatible(_)) if !self.keep_installed => {
                self.start_daemon("--detach --replace").await?;
                self.wait_for_daemon(kind, DaemonStart::Replacement).await
            }
            Err(error) => Err(error),
        }
    }

    /// Opens a channel to the socket of the daemon. Returns `None` if no
    /// daemon listens.
    async fn open(&self) -> Result<Option<EnvelopeStream>, ClientError> {
        let connection = self.connection().await?;
        match connection
            .open_unix_socket(&self.installation.daemon_socket)
            .await
        {
            Ok(stream) => Ok(Some(stream)),
            Err(SshError::SocketUnavailable) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// The release target of the host.
    pub(crate) fn release_target(&self) -> &str {
        &self.installation.target
    }

    /// Sends the package of `archive` to `~/.nomux/downloads/<unique>` on
    /// the host. Gives that directory below the home directory, and the
    /// path of the package directory. The
    /// names of a package have only the characters of
    /// `archive_entries::is_path_character`, thus each path is safe in
    /// double quotes.
    pub(crate) async fn stage_package(
        &self,
        archive: &ExtensionArchive,
    ) -> Result<(String, String), ClientError> {
        let connection = self.connection().await?;
        let run = async |what: &str, script: String, input: &[u8]| {
            let output = connection.run(&remote_shell(&script), input).await?;
            if output.succeeded() {
                Ok(output.stdout)
            } else {
                Err(bootstrap::script_failed(what, &output))
            }
        };
        let root = format!(".nomux/downloads/{}", bootstrap::unique_suffix());
        let package = format!("{root}/{}", archive.package);
        let script = format!(
            "umask 077 && mkdir -p \"$HOME/{package}\" && printf \"%s\\n\" \"$HOME/{package}\""
        );
        let path = run("the directory of the package", script, &[]).await?;
        let staged = async {
            for (path, file) in archive.files() {
                let path = format!("\"$HOME/{package}/{}\"", path.display());
                let (script, input) = match file {
                    None => (format!("umask 077 && mkdir -p {path}"), &[][..]),
                    Some((content, executable)) => {
                        let mode = if executable { 700 } else { 600 };
                        (
                            format!("umask 077 && cat > {path} && chmod {mode} {path}"),
                            content,
                        )
                    }
                };
                run("the upload of the package", script, input).await?;
            }
            Ok::<_, ClientError>(())
        };
        if let Err(error) = staged.await {
            self.remove_staged(&root).await;
            return Err(error);
        }
        Ok((root, String::from_utf8_lossy(&path).trim().to_owned()))
    }

    /// Removes the directory `~/.nomux/downloads/<unique>` of a package on
    /// the host. The package is in the extension directory of the daemon
    /// after an install.
    pub(crate) async fn remove_staged(&self, root: &str) {
        let script = format!("rm -rf \"$HOME/{root}\"");
        if let Ok(connection) = self.connection().await {
            let _ = connection.run(&remote_shell(&script), &[]).await;
        }
    }

    /// The SSH connection. Makes a new one if the connection ended.
    async fn connection(&self) -> Result<Arc<SshConnection>, ClientError> {
        let mut connection = self.connection.lock().await;
        if connection.is_closed() {
            *connection = Arc::new(SshConnection::connect(&self.target, &self.environment).await?);
        }
        Ok(Arc::clone(&connection))
    }

    /// Runs `nomuxd` of the version of this client on the host. The command
    /// ends when the daemon runs as a separate process.
    async fn start_daemon(&self, options: &str) -> Result<(), ClientError> {
        let command = remote_shell(&format!(
            "exec \"$HOME/.nomux/bin/{}/nomuxd\" {options}",
            self.installation.label
        ));
        let output = self.connection().await?.run(&command, &[]).await?;
        if output.succeeded() {
            return Ok(());
        }
        let reason = String::from_utf8_lossy(&output.stderr);
        Err(ClientError::DaemonStart(io::Error::other(format!(
            "`nomuxd {options}` failed on the host: {}",
            reason.trim()
        ))))
    }

    /// Connects until the daemon of this client answers. During a
    /// replacement, the earlier daemon can still answer, or it closes the
    /// connection when it stops.
    async fn wait_for_daemon(
        &self,
        kind: ClientKind,
        start: DaemonStart,
    ) -> Result<Client, ClientError> {
        let limit = match start {
            DaemonStart::New => START_TIMEOUT,
            DaemonStart::Replacement => REPLACE_TIMEOUT,
        };
        let deadline = Instant::now() + limit;
        loop {
            let not_ready = match self.running_client(kind).await {
                Ok(Some(client)) => return Ok(client),
                Ok(None) => None,
                Err(error @ ClientError::VersionIncompatible(_)) => Some(error),
                Err(error @ ClientError::Connection(_)) if start == DaemonStart::Replacement => {
                    Some(error)
                }
                Err(error) => return Err(error),
            };
            if Instant::now() < deadline {
                sleep(CONNECT_INTERVAL).await;
                continue;
            }
            if let Some(error) = not_ready {
                return Err(error);
            }
            let connection = self.connection().await?;
            return Err(if daemon_process_runs(&connection).await? {
                SshError::ForwardingRefused.into()
            } else {
                ClientError::Timeout(format!(
                    "the daemon on the host did not answer in {} seconds after its start. Its \
                     log is ~/.nomux/run/nomuxd.log on the host",
                    limit.as_secs()
                ))
            });
        }
    }
}

/// Returns `true` if the socket of the daemon exists on the host and the
/// process of the lock file runs.
///
/// OpenSSH answers a channel to a Unix socket in the same way when nothing
/// listens on the socket and when the server does not permit the channel.
/// A daemon that runs and cannot be reached means the second.
pub(crate) async fn daemon_process_runs(connection: &SshConnection) -> Result<bool, SshError> {
    let script = "d=\"$HOME/.nomux/run\"; p=$(cat \"$d/nomuxd.lock\" 2>/dev/null); \
                  [ -S \"$d/nomuxd.sock\" ] && [ -n \"$p\" ] && kill -0 \"$p\" 2>/dev/null";
    Ok(connection
        .run(&remote_shell(script), &[])
        .await?
        .succeeded())
}
