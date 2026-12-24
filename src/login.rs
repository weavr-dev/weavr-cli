//! Logging this computer in to a relay (`identity-1`): one flow for `weavr login` and for the
//! interface's team window. The service does it; this shows the code and waits.

use std::time::Duration;

use crate::account::Account;
use crate::commands::{
    EXIT_REFUSED, Failure, account_failure, call, connect_failure, failure, remote_failure,
    unexpected,
};
use crate::ipc::{self, Connection, Request, Response};
use crate::messages::Messages;
use crate::paths::StatePaths;

/// Where an account lives unless another relay is named (session-4 D-1).
const DEFAULT_SERVER: &str = "https://app.weavr.dev";

/// `WEAVR_SERVER`, for people who run their own relay, or else Weavr's.
pub(crate) fn default_server() -> String {
    std::env::var("WEAVR_SERVER")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_SERVER.to_owned())
}

pub(crate) fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "computer".to_owned())
}

/// What the person needs to confirm a login.
pub(crate) struct LoginStart {
    pub user_code: String,
    pub verification_uri: String,
}

/// A login waiting for its owner to confirm the code in a browser.
pub(crate) struct Pending {
    server: String,
    login: String,
    pub start: LoginStart,
}

async fn connected(paths: &StatePaths, m: &Messages) -> Result<Connection, Failure> {
    ipc::connect(paths)
        .await
        .map_err(|e| connect_failure(m, paths, e))
}

/// `None`: this computer is logged in already.
pub(crate) async fn begin(
    paths: &StatePaths,
    m: &Messages,
    server: String,
    name: String,
    dev: Option<&str>,
) -> Result<Option<Pending>, Failure> {
    start(paths, m, server, name, dev, false).await
}

/// The same from the interface, which also offers it when the relay has removed this computer:
/// the new login then takes the old one's place.
pub(crate) async fn begin_again(
    paths: &StatePaths,
    m: &Messages,
    server: String,
) -> Result<Option<Pending>, Failure> {
    start(paths, m, server, computer_name(), None, true).await
}

async fn start(
    paths: &StatePaths,
    m: &Messages,
    server: String,
    name: String,
    dev: Option<&str>,
    replace_removed: bool,
) -> Result<Option<Pending>, Failure> {
    let request = Request::LoginStart {
        server: server.clone(),
        name,
        dev: dev.map(str::to_owned),
        replace_removed,
    };
    match call(&mut connected(paths, m).await?, m, request).await? {
        Response::LoginStarted {
            login,
            user_code,
            verification_uri,
        } => Ok(Some(Pending {
            server,
            login,
            start: LoginStart {
                user_code,
                verification_uri,
            },
        })),
        Response::Error { code } if code == "already_logged_in" => Ok(None),
        other => Err(account_failure(m, &server, "", remote_failure, other)),
    }
}

impl Pending {
    /// Waits for the confirmation. The service then has the account and links; when this stops
    /// waiting, nothing comes of the login.
    pub async fn finish(self, m: &Messages, paths: &StatePaths) -> Result<Account, Failure> {
        let mut conn = connected(paths, m).await?;
        loop {
            let login = self.login.clone();
            match call(&mut conn, m, Request::LoginWait { login }).await? {
                Response::LoginWaiting { again_in_ms } => {
                    tokio::time::sleep(Duration::from_millis(again_in_ms)).await;
                }
                Response::LoggedIn { account } => return Ok(*account),
                Response::LoginRefused { reason } => {
                    return Err(failure(EXIT_REFUSED, not_completed(m, &reason)));
                }
                other @ (Response::Error { .. } | Response::RelayRefused { .. }) => {
                    let server = &self.server;
                    return Err(account_failure(m, server, "", remote_failure, other));
                }
                other => return Err(unexpected(m, format!("{other:?}"))),
            }
        }
    }
}

/// Why the relay did not let this computer in. Trying again does not help against a limit.
fn not_completed(m: &Messages, reason: &str) -> String {
    match reason {
        "too_many_devices" => m.get("error.too_many_devices"),
        _ => m.fmt("error.login_failed", &[("reason", reason)]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_with_too_many_computers_is_told_what_helps() {
        for lang in ["en", "tr"] {
            let m = Messages::for_language(lang);
            let text = not_completed(&m, "too_many_devices");
            assert!(text.contains("weavr devices remove"), "{text}");
            assert!(!text.contains("weavr login"), "{text}");
            assert!(not_completed(&m, "expired").contains("(expired)"));
        }
    }
}
