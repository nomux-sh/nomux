//! The decision of the user to trust the key of a host, as a write to the
//! file of known hosts.

use std::io;
use std::path::Path;

use super::host_key_check::HostKeyOffer;
use super::known_hosts::{HostKeyVerdict, add_host_key, hashed_host_name, names_are_hashed};
use super::{SshConnection, SshEnvironment, SshError, SshTarget};

/// Adds the key that `target` sends now to the first file of known hosts of
/// the user, if the key has the SHA-256 fingerprint `fingerprint`. The
/// file gets one new line, in the hashed form if its last line is hashed.
/// No other line changes and the configuration stays as it is.
///
/// The function does nothing if a file of known hosts already trusts the
/// key.
///
/// # Errors
///
/// Returns [`SshError::HostKeyMismatch`] if the key that the host sends has
/// another fingerprint, [`SshError::ChangedHostKey`] if a file has a
/// different key of the same type for the host (the function never
/// replaces a key), [`SshError::RevokedHostKey`] for a revoked key, and
/// [`SshError::Configuration`] if the configuration names no file of known
/// hosts for the user or the file cannot be written.
pub async fn accept_host_key(
    target: &SshTarget,
    environment: &SshEnvironment,
    fingerprint: &str,
) -> Result<(), SshError> {
    let offer = SshConnection::offered_host_key(target, environment).await?;
    match &offer.verdict {
        HostKeyVerdict::Trusted => return Ok(()),
        HostKeyVerdict::Unknown => {}
        HostKeyVerdict::Changed { file, line } => {
            return Err(SshError::ChangedHostKey {
                host: offer.host,
                key_type: offer.key_type,
                fingerprint: offer.fingerprint,
                file: file.clone(),
                line: *line,
            });
        }
        HostKeyVerdict::Revoked { file, line } => {
            return Err(SshError::RevokedHostKey {
                host: offer.host,
                file: file.clone(),
                line: *line,
            });
        }
    }
    if offer.fingerprint != fingerprint.trim() {
        return Err(SshError::HostKeyMismatch {
            host: offer.host,
            given: fingerprint.trim().to_owned(),
            offered: offer.fingerprint,
        });
    }
    write_key(&offer)
}

fn write_key(offer: &HostKeyOffer) -> Result<(), SshError> {
    let Some(file) = &offer.known_hosts_file else {
        return Err(configuration_error(
            Path::new(""),
            "the configuration names no file of known hosts for the user".to_owned(),
        ));
    };
    let add = || -> io::Result<()> {
        let name = if names_are_hashed(file)? {
            hashed_host_name(&offer.host)?
        } else {
            offer.host.clone()
        };
        add_host_key(file, &name, &offer.key_type, &offer.key_base64)
    };
    add().map_err(|error| {
        configuration_error(file, format!("the host key cannot be added: {error}"))
    })
}

fn configuration_error(file: &Path, problem: String) -> SshError {
    SshError::Configuration {
        file: file.to_owned(),
        line: 0,
        problem,
    }
}
