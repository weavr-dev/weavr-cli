//! What the interface keeps asking the service, on connections of their own: what the agents are
//! doing, which questions are open, how a terminal elsewhere ended.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;
use weavr_types::SessionId;

use super::Report;
use super::watch::Sample;
use crate::ipc::{self, AttachEvent, QuestionView, Request, Response, StageView, StatePaths};

/// How often agents' screens and teammates' questions are looked at (`adapter-2` D-1).
const AGENT_SAMPLE: Duration = Duration::from_secs(1);
/// The service's contract from which stages and questions have types.
const TYPED: u32 = 2;

/// Asks the service what the agents are doing and which questions are open, and reports it.
/// Ends when the interface does, or when the service is too old to know these requests.
pub(super) async fn watch_agents(paths: StatePaths, reports: mpsc::UnboundedSender<Report>) {
    let mut open = None;
    loop {
        tokio::time::sleep(AGENT_SAMPLE).await;
        if open.is_none() {
            open = ipc::connect(&paths).await.ok();
        }
        let Some(conn) = &mut open else { continue };
        let requests = match conn.contract >= TYPED {
            true => [Request::Stages, Request::Questions, Request::Conversations],
            false => [
                Request::AgentStages,
                Request::OpenQuestions,
                Request::Conversations,
            ],
        };
        for request in requests {
            let stages = matches!(request, Request::AgentStages);
            let sent = matches!(request, Request::Conversations);
            let report = match conn.call(request).await {
                Ok(Response::Stages { stages }) => Report::Agents(samples(stages)),
                Ok(Response::Questions { questions }) => Report::Questions(questions),
                Ok(Response::Json { value }) if stages => {
                    Report::Agents(samples(each(&value, |v| {
                        serde_json::from_value(v.clone()).ok()
                    })))
                }
                Ok(Response::Json { value }) if sent => Report::Asked(value),
                Ok(Response::Json { value }) => Report::Questions(each(&value, question_in)),
                Ok(Response::Error { code }) if crate::commands::unknown_to_service(&code) => {
                    return;
                }
                Ok(_) => continue,
                Err(_) => {
                    open = None;
                    break;
                }
            };
            if reports.send(report).is_err() {
                return;
            }
        }
    }
}

/// The objects of a list that can be read.
fn each<T>(list: &Value, read: impl Fn(&Value) -> Option<T>) -> Vec<T> {
    let list = list.as_array().into_iter().flatten();
    list.filter_map(read).collect()
}

fn samples(stages: Vec<StageView>) -> Vec<Sample> {
    let sample = |s: StageView| Sample {
        session: s.session_id,
        workspace: weavr_types::workspace_key(&s.workspace),
        folder: s.workspace,
        alias: s.alias,
        agent: s.name,
        stage: s.stage,
        background: s.background,
    };
    stages.into_iter().map(sample).collect()
}

/// A question from the reply to a decision, which leaves out what only an open one has, or
/// from a service of before the types.
pub(super) fn question_in(value: &Value) -> Option<QuestionView> {
    let mut whole = json!({
        "conversation_id": null, "grant_id": "", "from_device": "", "session_id": "",
        "alias": "", "draft": null, "source": null, "detail": null, "created_ms": 0,
        "updated_ms": 0, "expires_ms": 0, "automatic": false, "live": false, "queued": false,
        "stage": null,
    });
    let told = value.as_object()?.iter();
    let known = whole.as_object_mut()?;
    known.extend(told.map(|(k, v)| (k.clone(), v.clone())));
    serde_json::from_value(whole).ok()
}

/// A list of questions as tests write it.
#[cfg(test)]
pub(super) fn questions_in(list: &Value) -> Vec<QuestionView> {
    each(list, |value| {
        let mut whole = json!({"from": "elif", "question": "Which port?"});
        let told = value.as_object()?.clone();
        whole.as_object_mut()?.extend(told);
        question_in(&whole)
    })
}

/// Asks what a piece of background work did so far (`adapter-11`).
pub(super) fn look_at(paths: StatePaths, reports: mpsc::UnboundedSender<Report>, id: String) {
    tokio::spawn(async move {
        let mut conn = ipc::connect(&paths).await.ok()?;
        let work = match conn.call(Request::Work { id: id.clone() }).await.ok()? {
            Response::Work { work } => Some(work),
            Response::NotFound => None,
            _ => return None,
        };
        reports.send(Report::Work(id, work)).ok()
    });
}

/// Asks how a terminal of another workspace ended. Nothing is reported when nobody knows, or
/// when its owner ended it.
pub(super) fn ask_ending(
    paths: StatePaths,
    reports: mpsc::UnboundedSender<Report>,
    (id, alias, folder): (SessionId, String, PathBuf),
) {
    tokio::spawn(async move {
        let conn = ipc::connect(&paths).await.ok()?;
        let attached = conn.attach(&id.to_string(), 80, 24).await.ok()?;
        // One that runs after all is left as it is.
        if attached.session.state == weavr_types::SessionState::Running {
            return None;
        }
        let (_, mut reader, _writer) = attached.into_split();
        loop {
            if let AttachEvent::Ended {
                exit_code: code, ..
            } = reader.next_event().await.ok()?
            {
                let ended = Report::EndedElsewhere {
                    id,
                    alias,
                    folder,
                    code,
                };
                return reports.send(ended).ok();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_decision_answers_with_less_and_is_read_all_the_same() {
        let value = json!({
            "request_id": "req_1", "from": "elif", "question": "Which port?",
            "status": "sending", "failure_untold": false, "updated_ms": 7,
        });
        let question = question_in(&value).unwrap();
        assert_eq!((question.updated_ms, question.queued), (7, false));
        assert_eq!(question_in(&json!("sending")), None);
        let list = json!([value, {"status": 3}]);
        assert_eq!(each(&list, question_in).len(), 1, "one odd entry, one lost");
    }
}
