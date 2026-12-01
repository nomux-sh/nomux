//! The client library on a remote host with a real SSH server: the probe
//! that changes nothing, the unknown and the changed host key as errors
//! with fields, and the call that accepts a host key.
//!
//! A test that cannot start `sshd` writes `SKIPPED` and the reason to the
//! standard error and passes.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::Path;
use std::process::{Command, Stdio};

use nomux_client::{
    ClientError, ClientKind, NomuxOnHost, PendingHost, SshEnvironment, accept_host_key,
};
use nomux_end_to_end::{Impairment, ProcessGuard, RemoteHost, binary, generate_key, public_key};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The label of an installation that is not the one of this client.
const KEPT_LABEL: &str = "0.0.1-kept";
/// A line that `ssh-keygen -H` made for the host `192.0.2.61`.
const HASHED_LINE: &str = "|1|Mro6G1AXl+HitwBWwHyej6Scd98=|RMQw28Lxbz5jnalYvyarQ3+uH0w= \
     ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJG3OLmKvR+sGTLFUIGCan95CJPxX1xdaevc1zM4xZKU\n";

fn environment(remote: &RemoteHost) -> SshEnvironment {
    SshEnvironment {
        home: remote.client.home().to_owned(),
        user: "tester".to_owned(),
        agent_socket: None,
    }
}

/// The fingerprint of the key that the host sends, from the error of a
/// connection that does not know the key.
async fn offered_fingerprint(remote: &RemoteHost) -> String {
    match PendingHost::connect(&remote.ssh_target(), &environment(remote)).await {
        Err(ClientError::UnknownHostKey { fingerprint, .. }) => fingerprint,
        other => panic!("expected an unknown host key: {other:?}"),
    }
}

#[tokio::test]
async fn the_probe_of_a_host_without_nomux_writes_nothing_on_the_host() {
    let Some(remote) = RemoteHost::start_with(&[], Impairment::default()) else {
        return;
    };

    let pending = PendingHost::connect(&remote.ssh_target(), &environment(&remote))
        .await
        .unwrap();
    let probe = pending.probe(ClientKind::Desktop).await.unwrap();

    let system = if cfg!(target_os = "macos") {
        "Darwin"
    } else {
        "Linux"
    };
    assert_eq!(probe.system, system);
    assert_eq!(probe.nomux, NomuxOnHost::Absent);
    assert!(!remote.host.home().join(".nomux").exists());
}

#[tokio::test]
async fn the_probe_of_a_host_with_nomux_gives_the_label_and_the_daemon_version() {
    let Some(remote) = RemoteHost::start() else {
        return;
    };
    let pending = PendingHost::connect(&remote.ssh_target(), &environment(&remote))
        .await
        .unwrap();

    let without_daemon = pending.probe(ClientKind::Desktop).await.unwrap();
    assert_eq!(
        without_daemon.nomux,
        NomuxOnHost::Installed {
            labels: vec![VERSION.to_owned()],
            daemon_version: None,
        }
    );
    assert!(!remote.host.home().join(".nomux/run").exists());

    remote.add_as_vps();
    let with_daemon = pending.probe(ClientKind::Desktop).await.unwrap();
    assert_eq!(
        with_daemon.nomux,
        NomuxOnHost::Installed {
            labels: vec![VERSION.to_owned()],
            daemon_version: Some(VERSION.to_owned()),
        }
    );
}

#[tokio::test]
async fn an_unknown_host_key_is_an_error_with_its_fields_and_the_same_text() {
    let Some(remote) = RemoteHost::start() else {
        return;
    };
    fs::remove_file(remote.known_hosts_file()).unwrap();

    let error = PendingHost::connect(&remote.ssh_target(), &environment(&remote))
        .await
        .unwrap_err();

    let ClientError::UnknownHostKey {
        host,
        key_type,
        fingerprint,
        accept_command,
    } = &error
    else {
        panic!("expected an unknown host key: {error:?}");
    };
    assert_eq!(host, &remote.known_hosts_name());
    assert_eq!(key_type, "ssh-ed25519");
    assert!(fingerprint.starts_with("SHA256:"), "{fingerprint}");
    assert!(accept_command.contains(&remote.ssh_target()));
    assert!(error.to_string().starts_with(&format!(
        "the host key of {host} is not known. The host sent the ssh-ed25519 key with the \
         fingerprint {fingerprint}."
    )));
    assert!(!remote.known_hosts_file().exists());
}

#[tokio::test]
async fn the_fingerprint_of_the_host_adds_one_line_and_the_next_connect_works() {
    let Some(remote) = RemoteHost::start() else {
        return;
    };
    let other_key = remote.client.home().join("other_host_key");
    generate_key(&other_key);
    let before = format!(
        "other.example.com {}\n",
        public_key(&other_key.with_extension("pub"))
    );
    fs::write(remote.known_hosts_file(), &before).unwrap();
    let fingerprint = offered_fingerprint(&remote).await;

    accept_host_key(&remote.ssh_target(), &environment(&remote), &fingerprint)
        .await
        .unwrap();

    let after = fs::read_to_string(remote.known_hosts_file()).unwrap();
    let added = after.strip_prefix(&before).expect("no line changed");
    assert_eq!(added.lines().count(), 1, "{after}");
    assert!(added.starts_with(&format!("{} ssh-ed25519 ", remote.known_hosts_name())));
    PendingHost::connect(&remote.ssh_target(), &environment(&remote))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_file_with_hashed_names_gets_a_hashed_line() {
    let Some(remote) = RemoteHost::start() else {
        return;
    };
    fs::write(remote.known_hosts_file(), HASHED_LINE).unwrap();
    let fingerprint = offered_fingerprint(&remote).await;

    accept_host_key(&remote.ssh_target(), &environment(&remote), &fingerprint)
        .await
        .unwrap();

    let after = fs::read_to_string(remote.known_hosts_file()).unwrap();
    let added = after.strip_prefix(HASHED_LINE).expect("no line changed");
    assert!(added.starts_with("|1|"), "{added}");
    assert!(!added.contains("127.0.0.1"), "{added}");
    PendingHost::connect(&remote.ssh_target(), &environment(&remote))
        .await
        .unwrap();
}

#[tokio::test]
async fn another_fingerprint_is_refused_and_the_file_stays() {
    let Some(remote) = RemoteHost::start() else {
        return;
    };
    fs::remove_file(remote.known_hosts_file()).unwrap();

    let error = accept_host_key(
        &remote.ssh_target(),
        &environment(&remote),
        "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    )
    .await
    .unwrap_err();

    assert!(matches!(error, ClientError::Failed(_)), "{error:?}");
    assert!(error.to_string().contains("did not add the key"), "{error}");
    assert!(!remote.known_hosts_file().exists());
}

#[tokio::test]
async fn a_changed_host_key_is_an_error_with_its_fields_and_is_never_accepted() {
    let Some(remote) = RemoteHost::start() else {
        return;
    };
    let other_key = remote.client.home().join("other_host_key");
    generate_key(&other_key);
    remote.write_known_hosts(&public_key(&other_key.with_extension("pub")));
    let before = fs::read(remote.known_hosts_file()).unwrap();

    let error = PendingHost::connect(&remote.ssh_target(), &environment(&remote))
        .await
        .unwrap_err();
    let ClientError::ChangedHostKey {
        host,
        key_type,
        fingerprint,
        file,
        line,
    } = error
    else {
        panic!("expected a changed host key: {error:?}");
    };
    assert_eq!(host, remote.known_hosts_name());
    assert_eq!(key_type, "ssh-ed25519");
    assert_eq!(file, remote.known_hosts_file());
    assert_eq!(line, 1);

    let refused = accept_host_key(&remote.ssh_target(), &environment(&remote), &fingerprint)
        .await
        .unwrap_err();
    assert!(
        matches!(refused, ClientError::ChangedHostKey { .. }),
        "{refused:?}"
    );
    assert_eq!(fs::read(remote.known_hosts_file()).unwrap(), before);
}

/// Each file below `home` except the runtime directory and the data
/// directory of the daemon, with its mode and its content or its link
/// target.
fn host_files(home: &Path) -> BTreeMap<String, String> {
    fn walk(directory: &Path, home: &Path, files: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            let relative = path.strip_prefix(home).unwrap().display().to_string();
            if relative == ".nomux/run" || relative == ".local" || relative == "Library" {
                continue;
            }
            let metadata = fs::symlink_metadata(&path).unwrap();
            let content = if metadata.is_dir() {
                walk(&path, home, files);
                String::new()
            } else if metadata.is_symlink() {
                fs::read_link(&path).unwrap().display().to_string()
            } else {
                format!("{:?}", fs::read(&path).unwrap())
            };
            files.insert(relative, format!("{:o} {content}", metadata.mode()));
        }
    }
    let mut files = BTreeMap::new();
    walk(home, home, &mut files);
    files
}

/// Adds a second installation, `KEPT_LABEL`, to the host.
fn install_kept_label(remote: &RemoteHost) {
    let directory = remote.host.home().join(".nomux/bin").join(KEPT_LABEL);
    fs::create_dir_all(&directory).unwrap();
    for name in ["nomux", "nomuxd", "nomux-holder"] {
        symlink(binary(name), directory.join(name)).unwrap();
    }
}

#[tokio::test]
async fn use_installed_starts_the_daemon_of_the_label_and_writes_no_file() {
    let Some(remote) = RemoteHost::start() else {
        return;
    };
    install_kept_label(&remote);
    let before = host_files(remote.host.home());
    let pending = PendingHost::connect(&remote.ssh_target(), &environment(&remote))
        .await
        .unwrap();

    let host = pending
        .use_installed(KEPT_LABEL, ClientKind::Desktop)
        .await
        .unwrap();

    let mut client = host.client(ClientKind::Desktop).await.unwrap();
    assert_eq!(client.host_info().await.unwrap().daemon_version, VERSION);
    assert_eq!(host_files(remote.host.home()), before);
    assert!(remote.host.home().join(".nomux/run/nomuxd.sock").exists());
}

#[tokio::test]
async fn use_installed_with_an_unknown_label_fails_and_starts_no_daemon() {
    let Some(remote) = RemoteHost::start() else {
        return;
    };
    let pending = PendingHost::connect(&remote.ssh_target(), &environment(&remote))
        .await
        .unwrap();

    let error = pending
        .use_installed("9.9.9", ClientKind::Desktop)
        .await
        .unwrap_err();

    assert!(matches!(error, ClientError::Failed(_)), "{error:?}");
    assert!(!remote.host.home().join(".nomux/run").exists());
}

#[tokio::test]
async fn an_installation_without_a_common_protocol_version_is_an_error_with_both_versions() {
    let Some(remote) = RemoteHost::start() else {
        return;
    };
    install_kept_label(&remote);
    let mut old_daemon = ProcessGuard::spawn(
        Command::new(env!("CARGO_BIN_EXE_nomux-test-incompatible-daemon"))
            .env("HOME", remote.host.home())
            .stdout(Stdio::piped()),
    );
    let mut ready = String::new();
    BufReader::new(old_daemon.process().stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready, "ready\n");
    let before = host_files(remote.host.home());
    let pending = PendingHost::connect(&remote.ssh_target(), &environment(&remote))
        .await
        .unwrap();

    let error = pending
        .use_installed(KEPT_LABEL, ClientKind::Desktop)
        .await
        .unwrap_err();

    let ClientError::IncompatibleInstallation {
        installed, client, ..
    } = &error
    else {
        panic!("expected an incompatible installation: {error:?}");
    };
    assert_eq!(installed, KEPT_LABEL);
    assert_eq!(client, VERSION);
    assert_eq!(host_files(remote.host.home()), before);
    // The daemon that runs is not replaced.
    assert!(old_daemon.process().try_wait().unwrap().is_none());
}
