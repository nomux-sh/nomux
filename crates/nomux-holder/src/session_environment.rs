//! The environment of the command of a session: the environment of the
//! holder, with the changes of this module. The rule is in
//! `docs/daemon.md`, section "Environment of a session".
//!
//! The variables of the session let a program in the session tell the
//! daemon which session it is in, for example for `nomux status set`.

use std::env;
use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Command;

use nomux_core::{installed_companion, program_in_path};
use nomux_holder_protocol::SessionId;
use nomux_holder_protocol::discovery::{
    AGENT_SOCKET_DIRECTORY, AGENT_SOCKET_FILE, DAEMON_SOCKET_FILE,
};
use nomux_holder_protocol::sandbox::SandboxPlan;
use nomux_holder_protocol::wire::SessionToken;

/// The variable with the session identifier.
const SESSION_ID: &str = "NOMUX_SESSION_ID";
/// The variable with the path of the socket of the daemon.
const DAEMON_SOCKET: &str = "NOMUX_SOCK";
/// The variable with the token of the session.
const TOKEN: &str = "NOMUX_TOKEN";
/// The variable with the path of the `nomux` program of this installation.
const PROGRAM: &str = "NOMUX_BIN";
const PROGRAM_NAME: &str = "nomux";
const SEARCH_PATH: &str = "PATH";

/// The terminal of a session is the terminal of nomux, which follows
/// xterm, and not the terminal of a client.
const TERMINAL_TYPE: (&str, &str) = ("TERM", "xterm-256color");
const COLOR_SUPPORT: (&str, &str) = ("COLORTERM", "truecolor");

/// The variables that select the character set, in the sequence in which
/// the C library reads them.
const LOCALE_VARIABLES: [&str; 3] = ["LC_ALL", "LC_CTYPE", "LANG"];
#[cfg(target_os = "macos")]
const UTF8_CHARACTER_TYPE: &str = "UTF-8";
#[cfg(not(target_os = "macos"))]
const UTF8_CHARACTER_TYPE: &str = "C.UTF-8";

/// The variables that describe the terminal of the process that started
/// the daemon. They are false in a session.
const STARTER_TERMINAL_VARIABLES: [&str; 4] =
    ["COLUMNS", "LINES", "TERM_PROGRAM", "TERM_PROGRAM_VERSION"];

/// The variables of sockets of the user outside nomux: a sandboxed command
/// must not find them. The sandbox refuses the sockets too, where the
/// kernel can.
const SANDBOX_REMOVED_VARIABLES: [&str; 4] = [
    "SSH_AUTH_SOCK",
    "GPG_AGENT_INFO",
    "DBUS_SESSION_BUS_ADDRESS",
    "DOCKER_HOST",
];

/// The changes to the environment of the holder for the command.
pub(crate) struct CommandEnvironment {
    set: Vec<(&'static str, OsString)>,
    remove: &'static [&'static str],
}

impl CommandEnvironment {
    /// The environment of the command of a session. The daemon listens in
    /// the runtime directory of the holder.
    pub(crate) fn of_session(
        session_id: &SessionId,
        runtime_directory: &Path,
        token: &SessionToken,
    ) -> Self {
        let mut set = vec![
            (SESSION_ID, session_id.as_str().into()),
            (
                DAEMON_SOCKET,
                runtime_directory.join(DAEMON_SOCKET_FILE).into(),
            ),
            (TOKEN, token.as_str().into()),
            (TERMINAL_TYPE.0, TERMINAL_TYPE.1.into()),
            (COLOR_SUPPORT.0, COLOR_SUPPORT.1.into()),
        ];
        if !has_locale() {
            set.push(("LC_CTYPE", UTF8_CHARACTER_TYPE.into()));
        }
        set.extend(program_variables());
        Self { set, remove: &[] }
    }

    /// The changes for a command in the sandbox of `plan`: `NOMUX_SOCK` is
    /// the agent socket of the daemon, `TMPDIR` is the temporary directory
    /// of the session, and the variables of other sockets are removed.
    pub(crate) fn sandboxed(&mut self, runtime_directory: &Path, plan: &SandboxPlan) {
        let agent_socket = runtime_directory
            .join(AGENT_SOCKET_DIRECTORY)
            .join(AGENT_SOCKET_FILE);
        for (name, value) in &mut self.set {
            if *name == DAEMON_SOCKET {
                *value = agent_socket.clone().into();
            }
        }
        if let Some(temporary) = &plan.temporary {
            self.set.push(("TMPDIR", temporary.into()));
        }
        self.remove = &SANDBOX_REMOVED_VARIABLES;
    }

    pub(crate) fn apply(self, command: &mut Command) {
        for name in STARTER_TERMINAL_VARIABLES.iter().chain(self.remove) {
            command.env_remove(name);
        }
        command.env_remove(SessionToken::HOLDER_VARIABLE);
        command.envs(self.set);
    }
}

/// `NOMUX_BIN`, and `PATH` with the directory of the `nomux` program at its
/// end if no `nomux` is in `PATH` yet: an installed `nomux` of the user stays
/// the first. Nothing if this installation has no `nomux` program.
fn program_variables() -> Vec<(&'static str, OsString)> {
    let Some(program) = installed_companion(PROGRAM_NAME) else {
        return Vec::new();
    };
    let mut variables = vec![(PROGRAM, program.clone().into_os_string())];
    if program_in_path(PROGRAM_NAME).is_none()
        && let (Some(directory), Some(search_path)) = (program.parent(), env::var_os(SEARCH_PATH))
    {
        let directories = env::split_paths(&search_path).chain([directory.to_path_buf()]);
        if let Ok(joined) = env::join_paths(directories) {
            variables.push((SEARCH_PATH, joined));
        }
    }
    variables
}

/// `true` if a variable of the locale has a value. Without one, the C
/// library uses the locale `C`, which has no characters outside ASCII.
fn has_locale() -> bool {
    LOCALE_VARIABLES
        .iter()
        .any(|name| env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// The token of this start of the session: the one that the daemon gave in
/// the environment of the holder, else one from random bytes of the
/// operating system.
pub(crate) fn token() -> io::Result<SessionToken> {
    if let Some(text) = env::var_os(SessionToken::HOLDER_VARIABLE) {
        return text.to_str().and_then(SessionToken::parse).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is not a token", SessionToken::HOLDER_VARIABLE),
            )
        });
    }
    let mut random = [0; SessionToken::RANDOM_LENGTH];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    Ok(SessionToken::from_random(random))
}
