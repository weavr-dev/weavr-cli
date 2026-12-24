//! What an open surface keeps looking at: what the agents are doing, and teammates' questions.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use weavr_types::{Child, Stage};

/// A running session with a known tool in it, as its screen shows it (`adapter-2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageView {
    pub session_id: String,
    pub workspace: PathBuf,
    /// The session's name.
    pub alias: String,
    /// The tool's stable name, and the one for people.
    pub agent: String,
    pub name: String,
    /// `None`: the screen does not tell.
    pub stage: Option<Stage>,
    /// What goes on although its turn ended. `None` while the screen does not tell, which is
    /// not the same as none; also from a service that did not look for it yet.
    #[serde(default)]
    pub background: Option<Vec<Child>>,
}

/// A teammate's question to a session of this computer (`conversation-2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionView {
    pub request_id: String,
    pub conversation_id: Option<String>,
    pub grant_id: String,
    /// Login and computer of who asks.
    pub from: String,
    pub from_device: String,
    pub session_id: String,
    pub alias: String,
    pub question: String,
    /// `delivered`: waits to be accepted; `running`: is being answered; `draft`: an answer waits
    /// to be released; `sending`, `ready`: released, on its way; `answered`, `declined`,
    /// `discarded`, `cancelled`, `revoked`, `expired`, `failed`: how it ended.
    pub status: String,
    pub draft: Option<String>,
    pub source: Option<String>,
    /// Why it ended, or where the draft comes from: a code.
    pub detail: Option<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub expires_ms: i64,
    /// The share let it in without asking.
    pub automatic: bool,
    /// The agent's answer is shown to its owner before it goes (`policy-3`).
    #[serde(default)]
    pub approve_answer: bool,
    /// The agent open in the session answers it.
    pub live: bool,
    /// While it is being answered: it waits for the agent, or for its owner to stop typing.
    pub queued: bool,
    pub stage: Option<Stage>,
    /// While it is `queued`: what for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_for: Option<QuestionWait>,
    /// While it waits to be accepted: how it would be answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub way: Option<QuestionWay>,
}

/// How a session's agent can be asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionWay {
    /// Where it is open.
    Live,
    /// No known agent is open there.
    None,
    /// Not at all: Weavr cannot have this tool answer. Its owner can write the answer, which is
    /// also right for a way that a surface was built too early to know.
    #[serde(other)]
    Yourself,
}

/// What an accepted question waits for before it can be typed into the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionWait {
    /// The agent works on something else.
    Busy,
    /// The agent asks its owner something.
    NeedsOwner,
    /// Text its owner has not sent is in the input row.
    Typing,
    /// The agent has another teammate's question.
    OtherQuestion,
    /// The agent's input row is not on its screen. After a while the question goes back to its
    /// owner.
    Unseen,
    /// The relay cannot be asked whether the grant still stands.
    Unverified,
    /// A surface was built too early to know what for.
    #[serde(other)]
    Unknown,
}

impl QuestionWait {
    /// Its name in messages and catalogs.
    pub fn code(self) -> &'static str {
        match self {
            QuestionWait::Busy => "busy",
            QuestionWait::NeedsOwner => "needs_owner",
            QuestionWait::Typing => "typing",
            QuestionWait::OtherQuestion => "other_question",
            QuestionWait::Unseen => "unseen",
            QuestionWait::Unverified => "unverified",
            QuestionWait::Unknown => "unknown",
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use serde_json::json;
    use weavr_types::Kind;

    use super::*;

    /// Surfaces from before these types read the same objects by their field names.
    #[test]
    fn the_field_names_are_a_contract() {
        let stage = json!({
            "session_id": "ses_1", "workspace": "shop-api", "alias": "api",
            "agent": "claude-code", "name": "Claude Code", "stage": "tool",
            "background": [{"kind": "shell", "name": "npm run dev"}],
        });
        let view: StageView = serde_json::from_value(stage.clone()).unwrap();
        assert_eq!(view.stage, Some(Stage::Tool));
        assert_eq!(view.background.as_ref().unwrap()[0].kind, Kind::Shell);
        assert_eq!(json!(view), stage);

        let question = json!({
            "request_id": "req_1", "conversation_id": "cnv_1", "grant_id": "grt_1",
            "from": "elif", "from_device": "pc", "session_id": "ses_1", "alias": "api",
            "question": "Hangi port?", "status": "delivered", "draft": null, "source": null,
            "detail": null, "created_ms": 1, "updated_ms": 2, "expires_ms": 3,
            "automatic": false, "approve_answer": true, "live": false, "queued": false, "stage": null, "way": "live",
        });
        let view: QuestionView = serde_json::from_value(question.clone()).unwrap();
        assert_eq!(view.way, Some(QuestionWay::Live));
        assert_eq!(view.waits_for, None);
        assert_eq!(json!(view), question);
        let mut queued = question;
        queued["waits_for"] = json!("needs_owner");
        let view: QuestionView = serde_json::from_value(queued.clone()).unwrap();
        assert_eq!(view.waits_for, Some(QuestionWait::NeedsOwner));
        assert_eq!(json!(view), queued);
    }

    /// One unknown word must not make a whole reply unreadable, which looks like a lost service.
    #[test]
    fn a_later_service_may_know_more_words() {
        let read = |text: &str| json!(text);
        let way: QuestionWay = serde_json::from_value(read("by_post")).unwrap();
        assert_eq!(way, QuestionWay::Yourself);
        let stage: Stage = serde_json::from_value(read("dreaming")).unwrap();
        assert_eq!(stage, Stage::Working);
        let wait: QuestionWait = serde_json::from_value(read("full_moon")).unwrap();
        assert_eq!(wait, QuestionWait::Unknown);
        for wait in [
            QuestionWait::Busy,
            QuestionWait::NeedsOwner,
            QuestionWait::Typing,
            QuestionWait::OtherQuestion,
            QuestionWait::Unseen,
            QuestionWait::Unverified,
        ] {
            assert_eq!(json!(wait), json!(wait.code()));
        }
        let kind: Kind = serde_json::from_value(read("robot")).unwrap();
        assert_eq!(kind, Kind::Task);
        for way in [QuestionWay::Live, QuestionWay::None, QuestionWay::Yourself] {
            assert_eq!(
                serde_json::from_value::<QuestionWay>(json!(way)).unwrap(),
                way
            );
        }
        for stage in [Stage::Working, Stage::Idle, Stage::Tool] {
            assert_eq!(
                serde_json::from_value::<Stage>(json!(stage)).unwrap(),
                stage
            );
        }
    }

    #[test]
    fn an_earlier_service_left_the_background_out() {
        let stage = json!({
            "session_id": "ses_1", "workspace": "shop-api", "alias": "api",
            "agent": "codex", "name": "Codex", "stage": null,
        });
        let view: StageView = serde_json::from_value(stage).unwrap();
        assert_eq!((view.stage, view.background), (None, None));
    }
}
