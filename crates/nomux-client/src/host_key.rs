//! The decision of the user about the key of a remote host.

use nomux_transport::ssh::{self, SshEnvironment, SshTarget};

use crate::ClientError;

/// Trusts the key that the remote host `ssh_target` sends now, after the
/// user compared its fingerprint. The caller gets the fingerprint from
/// [`ClientError::UnknownHostKey`].
///
/// The function connects as far as the host key, authenticates nobody and
/// runs nothing on the host. If the key has the SHA-256 fingerprint
/// `fingerprint`, it adds one line for the key to the first file of known
/// hosts that the SSH configuration names for the user. The line is hashed
/// if the last line of the file is hashed. No other line of the file
/// changes, and `StrictHostKeyChecking` stays as it is. If a file of known
/// hosts already trusts the key, nothing changes.
///
/// The function never accepts a changed key and never replaces a line.
///
/// # Errors
///
/// Returns [`ClientError::ChangedHostKey`] if a file has a different key
/// of the same type for the host, [`ClientError::Failed`] if the host sends
/// a key with another fingerprint, if the key is revoked, or if the file
/// cannot be written, and the errors of the connection.
pub async fn accept_host_key(
    ssh_target: &str,
    environment: &SshEnvironment,
    fingerprint: &str,
) -> Result<(), ClientError> {
    let target: SshTarget = ssh_target.parse()?;
    Ok(ssh::accept_host_key(&target, environment, fingerprint).await?)
}
