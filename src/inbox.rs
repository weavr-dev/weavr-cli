//! `weavr ask @login/session`, `weavr inbox …` and `weavr conversation …` (`conversation-1`
//! §4). The rules live in the local service and the relay; this surface says them.

use std::io::IsTerminal;
use std::time::Duration;

use serde_json::Value;
use weavr_client::QuestionWait;

use crate::commands::{
    EXIT_REFUSED, EXIT_UNEXPECTED, EXIT_UNREACHABLE, EXIT_USAGE, Failure, Outcome, account_failure,
    account_here, call, confirmed, failure, interactive, print_json, printable, remote_failure,
    text_field, unexpected,
};
use crate::ipc::{Connection, Request, Response};
use crate::messages::Messages;
use crate::paths::StatePaths;
use crate::{ConversationAction, InboxAction};

/// How often a waiting `weavr ask` looks at its request.
const POLL: Duration = Duration::from_millis(500);

pub(crate) fn reply_failure(m: &Messages, id: &str, reply: Response) -> Failure {
    match reply {
        Response::NotFound => failure(
            EXIT_UNREACHABLE,
            m.fmt("error.request_not_found", &[("id", &printable(id))]),
        ),
        Response::Error { code } => {
            let (exit, key) = match code.as_str() {
                "refused_from_session" => (EXIT_REFUSED, "error.refused_from_session"),
                "caller_unverified" => (EXIT_REFUSED, "error.caller_unverified"),
                "not_linked" => (EXIT_UNREACHABLE, "error.not_linked"),
                "not_waiting" => (EXIT_USAGE, "error.inbox_not_waiting"),
                "no_draft" => (EXIT_USAGE, "error.inbox_no_draft"),
                "already_ended" => (EXIT_USAGE, "error.inbox_ended"),
                "expired" | "revoked" => (EXIT_REFUSED, "error.inbox_gone"),
                "unverified" => (EXIT_UNREACHABLE, "error.inbox_unverified"),
                "no_agent" => (EXIT_UNREACHABLE, "error.inbox_no_agent"),
                "cannot_answer" => (EXIT_UNREACHABLE, "error.inbox_cannot_answer"),
                "answering_question" => (EXIT_REFUSED, "error.answering_question"),
                "empty_question" => (EXIT_USAGE, "error.empty_question"),
                _ => return unexpected(m, code),
            };
            failure(exit, m.get(key))
        }
        other => unexpected(m, format!("{other:?}")),
    }
}

async fn json_reply(
    conn: &mut Connection,
    m: &Messages,
    id: &str,
    request: Request,
) -> Result<Value, Failure> {
    match call(conn, m, request).await? {
        Response::Json { value } => Ok(value),
        other => Err(reply_failure(m, id, other)),
    }
}

pub(crate) fn source_label(m: &Messages, source: &str) -> String {
    match source {
        "separate_call" | "selected_summary" => m.get("ask.source.separate_call"),
        "owner" => m.get("ask.source.owner"),
        _ => m.get("ask.source.owner_side"),
    }
}

/// The shared session `@login/name` stands for, from the sessions shared with me.
pub(crate) async fn shared_session(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
    target: &str,
) -> Result<Value, Failure> {
    let server = account_here(paths, m)?.server;
    let Some((owner, name)) = target.trim_start_matches('@').split_once('/') else {
        return Err(failure(EXIT_USAGE, m.get("error.remote_target")));
    };
    let list = match call(conn, m, Request::TeamSessions).await? {
        Response::Json { value } => value,
        other => return Err(account_failure(m, &server, "", remote_failure, other)),
    };
    let owner = owner.to_lowercase();
    let found: Vec<Value> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| text_field(s, "owner").to_lowercase() == owner)
        .filter(|s| text_field(s, "alias") == name || text_field(s, "session_id") == name)
        .cloned()
        .collect();
    match found.as_slice() {
        [one] => Ok(one.clone()),
        // Nothing shared under that name looks the same as nothing at all (D-9).
        [] => Err(failure(
            EXIT_UNREACHABLE,
            m.fmt(
                "error.remote_not_available",
                &[("target", &printable(target))],
            ),
        )),
        many => {
            let ids: Vec<String> = many.iter().map(|s| text_field(s, "session_id")).collect();
            Err(failure(
                EXIT_USAGE,
                m.fmt(
                    "error.remote_ambiguous",
                    &[("target", &printable(target)), ("ids", &ids.join(", "))],
                ),
            ))
        }
    }
}

/// What an ended request means for the asker, with its exit code.
pub(crate) fn ending(m: &Messages, status: &str) -> Option<Failure> {
    let (exit, key) = match status {
        "answered" => return None,
        "declined" => (EXIT_REFUSED, "ask.declined"),
        "revoked" | "not_available" => (EXIT_REFUSED, "ask.not_available"),
        "expired" => (EXIT_REFUSED, "ask.expired"),
        "limit_exceeded" => (EXIT_REFUSED, "ask.limit_exceeded"),
        "capability_unavailable" => (EXIT_REFUSED, "ask.capability_unavailable"),
        "offline" => (EXIT_UNREACHABLE, "ask.offline"),
        "cancelled" => (EXIT_USAGE, "ask.cancelled"),
        "failed" => (EXIT_UNEXPECTED, "ask.failed"),
        _ => return None,
    };
    Some(failure(exit, m.get(key)))
}

pub(crate) fn waiting(status: &str) -> bool {
    matches!(status, "sending" | "delivered" | "pending_approval")
}

pub async fn ask_remote(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
    target: &str,
    question: &str,
    json: bool,
    timeout: u64,
) -> Outcome {
    let session = shared_session(conn, paths, m, target).await?;
    if crate::team::shown_state(&session) == "no_agent" {
        eprintln!("{}", m.get("ask.no_agent_there"));
    }
    let request = Request::AskRemote {
        owner: text_field(&session, "owner"),
        alias: text_field(&session, "alias"),
        session_id: text_field(&session, "session_id"),
        text: question.to_owned(),
        // A script or an agent looks for the answer itself.
        tell: std::io::stdout().is_terminal(),
    };
    let sent = json_reply(conn, m, target, request).await?;
    let id = text_field(&sent, "request_id");
    eprintln!(
        "{}",
        m.fmt("ask.sent", &[("target", &printable(target)), ("id", &id)])
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout);
    let mut current = sent;
    while waiting(&text_field(&current, "status")) {
        if tokio::time::Instant::now() >= deadline {
            // AC-6: the command stops waiting; the request lives on.
            return Err(failure(5, m.fmt("ask.still_waiting", &[("id", &id)])));
        }
        tokio::time::sleep(POLL).await;
        current = json_reply(
            conn,
            m,
            &id,
            Request::Conversation {
                request_id: id.clone(),
            },
        )
        .await?;
    }
    if json {
        print_json(&current, m)?;
        return ending(m, &text_field(&current, "status")).map_or(Ok(()), Err);
    }
    if let Some(f) = ending(m, &text_field(&current, "status")) {
        return Err(f);
    }
    // Someone else's text: no escape sequences reach this terminal (review I5, WR-SEC-06).
    println!("{}", printable_text(&text_field(&current, "answer")));
    eprintln!("{}", source_label(m, &text_field(&current, "source")));
    Ok(())
}

pub async fn conversation(
    conn: &mut Connection,
    m: &Messages,
    action: ConversationAction,
) -> Outcome {
    match action {
        ConversationAction::List { json } => {
            let list = json_reply(conn, m, "", Request::Conversations).await?;
            if json {
                return print_json(&list, m);
            }
            let sent = list.as_array().map_or(&[][..], Vec::as_slice);
            println!(
                "{}",
                crate::output::asked_table(sent, m, crate::output::now_ms())
            );
            Ok(())
        }
        ConversationAction::Show { id, json } => {
            let sent = json_reply(
                conn,
                m,
                &id,
                Request::Conversation {
                    request_id: id.clone(),
                },
            )
            .await?;
            if json {
                return print_json(&sent, m);
            }
            println!(
                "{}",
                m.fmt(
                    "conversation.header",
                    &[
                        (
                            "target",
                            &format!(
                                "@{}/{}",
                                printable(&text_field(&sent, "owner")),
                                printable(&text_field(&sent, "alias"))
                            )
                        ),
                        (
                            "status",
                            &m.get(&format!("request_state.{}", text_field(&sent, "status")))
                        ),
                    ]
                )
            );
            println!("? {}", printable_text(&text_field(&sent, "question")));
            if text_field(&sent, "status") == "answered" {
                println!("{}", printable_text(&text_field(&sent, "answer")));
                eprintln!("{}", source_label(m, &text_field(&sent, "source")));
            }
            Ok(())
        }
        ConversationAction::Cancel { id } => {
            let sent = json_reply(
                conn,
                m,
                &id,
                Request::CancelRequest {
                    request_id: id.clone(),
                },
            )
            .await?;
            let key = if text_field(&sent, "status") == "cancelled" {
                "conversation.cancelled"
            } else {
                "conversation.already_ended"
            };
            println!("{}", m.get(key));
            Ok(())
        }
    }
}

/// Text from another person, shown in this terminal without control characters but with its
/// line breaks (WR-SEC-06).
pub(crate) fn printable_text(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect()
}

pub async fn inbox(
    conn: &mut Connection,
    m: &Messages,
    action: Option<InboxAction>,
    json: bool,
) -> Outcome {
    let Some(action) = action else {
        let list = json_reply(conn, m, "", Request::Inbox).await?;
        if json {
            return print_json(&list, m);
        }
        let items = list.as_array().cloned().unwrap_or_default();
        if items.is_empty() {
            println!("{}", m.get("inbox.empty"));
            return Ok(());
        }
        println!("{}", m.get("inbox.header"));
        for i in &items {
            let question: String = printable(&text_field(i, "question"))
                .chars()
                .take(60)
                .collect();
            println!(
                "{}\t@{}\t{}\t{}\t{}",
                text_field(i, "request_id"),
                printable(&text_field(i, "from")),
                printable(&text_field(i, "alias")),
                state_text(m, i),
                question
            );
        }
        return Ok(());
    };
    match action {
        InboxAction::Show { id, json } => {
            let item = json_reply(
                conn,
                m,
                &id,
                Request::InboxShow {
                    request_id: id.clone(),
                },
            )
            .await?;
            if json {
                return print_json(&item, m);
            }
            print_card(m, &item);
            Ok(())
        }
        InboxAction::Accept { id } => {
            json_reply(
                conn,
                m,
                &id,
                Request::InboxAccept {
                    request_id: id.clone(),
                },
            )
            .await?;
            println!("{}", m.fmt("inbox.accepted", &[("id", &id)]));
            Ok(())
        }
        InboxAction::Decline { id } => {
            json_reply(
                conn,
                m,
                &id,
                Request::InboxDecline {
                    request_id: id.clone(),
                },
            )
            .await?;
            println!("{}", m.get("inbox.declined"));
            Ok(())
        }
        InboxAction::Discard { id } => {
            json_reply(
                conn,
                m,
                &id,
                Request::InboxDiscard {
                    request_id: id.clone(),
                },
            )
            .await?;
            println!("{}", m.get("inbox.discarded"));
            Ok(())
        }
        InboxAction::Release { id, text, yes } => {
            let item = json_reply(
                conn,
                m,
                &id,
                Request::InboxShow {
                    request_id: id.clone(),
                },
            )
            .await?;
            let outgoing = text.clone().unwrap_or_else(|| text_field(&item, "draft"));
            let revoked = || failure(EXIT_REFUSED, m.get("inbox.release_revoked"));
            match text_field(&item, "status").as_str() {
                "draft" | "ready" => {}
                "delivered" if text.is_some() => {}
                // Its agent does not have it yet.
                "running" if text.is_some() && waits_for(&item).is_some() => {}
                "revoked" => return Err(revoked()),
                _ => return Err(failure(EXIT_USAGE, m.get("error.inbox_no_draft"))),
            }
            if !yes {
                // The owner sees exactly what leaves, and that it cannot be taken back (WR-UI-11).
                let preview = m.fmt(
                    "inbox.release_preview",
                    &[
                        ("login", &printable(&text_field(&item, "from"))),
                        ("answer", &printable_text(&outgoing)),
                    ],
                );
                if !interactive() {
                    println!("{preview}");
                    return Err(failure(EXIT_USAGE, m.get("error.confirm_release")));
                }
                eprintln!("{preview}");
                if !confirmed(&m.get("prompt.release")) {
                    return Err(failure(EXIT_USAGE, m.get("error.cancelled")));
                }
            }
            let after = json_reply(
                conn,
                m,
                &id,
                Request::InboxRelease {
                    request_id: id.clone(),
                    text,
                },
            )
            .await?;
            let key = match text_field(&after, "status").as_str() {
                "revoked" => return Err(revoked()),
                _ => "inbox.released",
            };
            println!("{}", m.get(key));
            Ok(())
        }
    }
}

/// Why an agent did not answer: a code, and behind it what its tool said.
pub(crate) fn why_text(m: &Messages, detail: &str) -> String {
    let (code, words) = detail.split_once(": ").unwrap_or((detail, ""));
    let key = format!("inbox.why.{code}");
    match (m.get(&key), words) {
        (known, _) if known == key => printable(detail),
        (known, "") => known,
        (known, words) => format!("{known}: {}", printable(words)),
    }
}

/// What an accepted question waits for, while its agent does not have it yet.
fn waits_for(item: &Value) -> Option<QuestionWait> {
    serde_json::from_value(item.get("waits_for")?.clone()).ok()?
}

/// The same in a sentence; `None` from a service that does not say.
pub(crate) fn wait_text(m: &Messages, wait: Option<QuestionWait>) -> String {
    let wait = wait.unwrap_or(QuestionWait::Unknown);
    m.get(&format!("inbox.waits.{}", wait.code()))
}

fn state_text(m: &Messages, item: &Value) -> String {
    match waits_for(item) {
        Some(_) => m.get("inbox_state.queued"),
        None => m.get(&format!("inbox_state.{}", text_field(item, "status"))),
    }
}

/// The approval card (WR-UI-03): who, from where, which capability, which session, what they
/// ask, and what leaves if approved.
fn print_card(m: &Messages, item: &Value) {
    let args = [
        ("login", printable(&text_field(item, "from"))),
        ("device", printable(&text_field(item, "from_device"))),
        ("alias", printable(&text_field(item, "alias"))),
        ("status", state_text(m, item)),
    ];
    let borrowed: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
    println!("{}", m.fmt("inbox.card", &borrowed));
    println!("? {}", printable_text(&text_field(item, "question")));
    match text_field(item, "status").as_str() {
        "delivered" => {
            let why = text_field(item, "detail");
            if !why.is_empty() {
                println!(
                    "{}",
                    m.fmt("inbox.card_back", &[("why", &why_text(m, &why))])
                );
                let id = text_field(item, "request_id");
                println!("{}", m.fmt("inbox.card_back_next", &[("id", &id)]));
            }
            println!(
                "{}",
                m.fmt(
                    "inbox.card_next_accept",
                    &[("id", &text_field(item, "request_id"))]
                )
            );
        }
        "running" => match waits_for(item) {
            Some(wait) => {
                println!("{}", wait_text(m, Some(wait)));
                let id = text_field(item, "request_id");
                println!("{}", m.fmt("inbox.card_back_next", &[("id", &id)]));
            }
            None => println!("{}", m.get("inbox.card_running")),
        },
        // What left without its owner reading it first can be read afterwards.
        "sending" | "ready" | "answered" if !text_field(item, "draft").is_empty() => {
            println!("{}", m.get("inbox.card_sent"));
            println!("{}", printable_text(&text_field(item, "draft")));
        }
        "draft" => {
            if text_field(item, "detail") == "from_screen" {
                println!("{}", m.get("inbox.card_from_screen"));
            }
            println!("{}", m.get("inbox.card_draft"));
            println!("{}", printable_text(&text_field(item, "draft")));
            eprintln!("{}", source_label(m, &text_field(item, "source")));
            println!(
                "{}",
                m.fmt(
                    "inbox.card_next_release",
                    &[("id", &text_field(item, "request_id"))]
                )
            );
        }
        _ => {}
    }
}
