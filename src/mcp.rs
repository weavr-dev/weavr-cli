//! `weavr mcp`: the narrow Weavr tools offered to local agents over MCP (stdio, JSON-RPC 2.0,
//! one message per line). Every tool calls the same core command as the CLI and refuses for
//! the same reasons with the same words (adapter-1 §4, AC-6, WR-ARC-02).

use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::agents::{self, AgentJson, AnswerJson};
use crate::commands::{Outcome, core_failure, unexpected};
use crate::ipc::{Asker, Connection, Request, Response};
use crate::messages::Messages;
use crate::output::SessionJson;

/// The MCP revision this server speaks when the client does not say.
const PROTOCOL_VERSION: &str = "2025-06-18";
/// How long `ask_agent` waits for the agent's answer.
const ASK_TIMEOUT_SECS: u64 = 300;

/// Tool descriptions are read by agents, not people, so they are not in the catalog.
fn tools(startable: &[String]) -> Value {
    let here = json!({"type": "string", "description": "A session here by alias or id."});
    let target = json!({"type": "string", "description": "A session here by alias or id, or a teammate's shared session as @login/alias."});
    json!([
        {
            "name": "list_agents",
            "description": "List the AI agents running in Weavr sessions on this computer. `description`, when there is one, says what a session looks after.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "get_agent_status",
            "description": "Which agent runs in a session and whether it is busy.",
            "inputSchema": {"type": "object", "properties": {"target": target}, "required": ["target"]}
        },
        {
            "name": "ask_agent",
            "description": "Ask the agent in another Weavr session a question. A session on this computer answers read-only: it changes no file and runs no command. For a teammate's session (@login/alias) the owner approves the question first, so this returns a request id and state; read the answer later with get_conversation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": target,
                    "question": {"type": "string"},
                    "wait_seconds": {"type": "integer", "description": "Teammates only: how long to wait for the answer before returning the state (0 by default)."}
                },
                "required": ["target", "question"]
            }
        },
        {
            "name": "start_agent",
            "description": "Start another AI agent in a terminal of its own on this computer, for work that can go on beside yours. It has the user's permissions and asks for its own. It sees nothing of your conversation: say in `task` what to do, in which files, and what to report at the end. Then call wait_for_agent, and ask_agent for the report. Another model means another agent.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tool": {"type": "string", "enum": startable},
                    "task": {"type": "string"},
                    "model": {"type": "string", "description": "As the tool calls it; for opencode as provider/model. The tool's own choice without it."},
                    "name": {"type": "string", "description": "What to call the terminal."},
                    "cwd": {"type": "string", "description": "The folder it works in; this one without it."}
                },
                "required": ["tool", "task"]
            }
        },
        {
            "name": "wait_for_agent",
            "description": "Wait until the agent in a session here stops working. `state` is idle (done), blocked (it asks its user something), gone (it ended), busy (the time was over) or unknown (the time was over and its screen does not tell).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": here,
                    "timeout_seconds": {"type": "integer", "description": "How long at most (60 by default, 600 at most)."}
                },
                "required": ["target"]
            }
        },
        {
            "name": "get_conversation",
            "description": "The state of a question sent to a teammate's session, and its answer once the owner sent it.",
            "inputSchema": {"type": "object", "properties": {"request_id": {"type": "string"}}, "required": ["request_id"]}
        }
    ])
}

fn reply(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// A tool result: the JSON both as text and as structured content.
fn tool_result(content: Value, is_error: bool) -> Value {
    json!({
        "content": [{"type": "text", "text": content.to_string()}],
        "structuredContent": content,
        "isError": is_error
    })
}

fn refusal(m: &Messages, target: &str, e: agents::CoreError) -> Value {
    let code = e.code().to_owned();
    let message = core_failure(m, target, e).message;
    tool_result(json!({"error": code, "message": message}), true)
}

/// The same path as `weavr agents start`.
async fn start_agent(conn: &mut Connection, m: &Messages, args: &Value) -> Value {
    let given = |name: &str| args.get(name).and_then(Value::as_str).map(str::to_owned);
    let new = agents::New {
        tool: given("tool").unwrap_or_default(),
        task: given("task"),
        model: given("model"),
        name: given("name"),
        cwd: given("cwd").map(Into::into),
    };
    match agents::start(conn, m, new).await {
        Ok(session) => tool_result(json!(SessionJson::from(&session)), false),
        Err(e) => {
            let refused = json!({"error": e.code, "message": e.failure.message});
            tool_result(refused, true)
        }
    }
}

/// The same path as `weavr agents wait`.
async fn wait_for_agent(conn: &mut Connection, m: &Messages, target: &str, secs: u64) -> Value {
    let waited = match agents::resolve(conn, target).await {
        Ok(session) => agents::wait(conn, &session, Duration::from_secs(secs))
            .await
            .map(|ended| agents::WaitedJson::new(&session, ended)),
        Err(e) => Err(e),
    };
    match waited {
        Ok(waited) => tool_result(json!(waited), false),
        Err(e) => refusal(m, target, e),
    }
}

/// A question to a teammate's session: the same path as `weavr ask @login/alias`.
async fn ask_teammate(
    conn: &mut Connection,
    paths: &crate::paths::StatePaths,
    m: &Messages,
    target: &str,
    question: &str,
    wait: u64,
) -> Value {
    let session = match crate::inbox::shared_session(conn, paths, m, target).await {
        Ok(s) => s,
        Err(f) => return tool_result(json!({"error": f.message}), true),
    };
    let field = |k: &str| session[k].as_str().unwrap_or_default().to_owned();
    let request = Request::AskRemote {
        owner: field("owner"),
        alias: field("alias"),
        session_id: field("session_id"),
        text: question.to_owned(),
        tell: false,
    };
    let mut current = match conn.call(request).await {
        Ok(Response::Json { value }) => value,
        Ok(Response::Error { code }) => return tool_result(json!({"error": code}), true),
        Ok(other) => return tool_result(json!({"error": format!("{other:?}")}), true),
        Err(e) => return tool_result(json!({"error": e.to_string()}), true),
    };
    let id = current["request_id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(wait.min(600));
    while matches!(
        current["status"].as_str(),
        Some("sending" | "delivered" | "pending_approval")
    ) && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if let Ok(Response::Json { value }) = conn
            .call(Request::Conversation {
                request_id: id.clone(),
            })
            .await
        {
            current = value;
        }
    }
    tool_result(conversation_json(&current), false)
}

/// What an agent may read of a sent question: no more than the person who asked sees.
fn conversation_json(sent: &Value) -> Value {
    json!({
        "request_id": sent["request_id"], "target": format!("@{}/{}", sent["owner"].as_str().unwrap_or_default(), sent["alias"].as_str().unwrap_or_default()),
        "status": sent["status"], "answer": sent["answer"], "source": sent["source"],
    })
}

async fn call_tool(
    conn: &mut Connection,
    paths: &crate::paths::StatePaths,
    m: &Messages,
    name: &str,
    args: &Value,
) -> Option<Value> {
    let target = args
        .get("target")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if name == "ask_agent"
        && let Err(e) = agents::may_ask(conn).await
    {
        return Some(refusal(m, &target, e));
    }
    if name == "ask_agent" && target.starts_with('@') {
        let question = args
            .get("question")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let wait = args
            .get("wait_seconds")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        return Some(ask_teammate(conn, paths, m, &target, question, wait).await);
    }
    if name == "get_conversation" {
        let id = args
            .get("request_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        return Some(
            match conn.call(Request::Conversation { request_id: id }).await {
                Ok(Response::Json { value }) => tool_result(conversation_json(&value), false),
                _ => tool_result(json!({"error": "not_found"}), true),
            },
        );
    }
    Some(match name {
        "list_agents" => match agents::list(conn).await {
            Ok(found) => {
                let items: Vec<AgentJson> = found.iter().map(AgentJson::from).collect();
                tool_result(json!({"agents": items}), false)
            }
            Err(e) => refusal(m, "", e),
        },
        "get_agent_status" => {
            let found = match agents::resolve(conn, &target).await {
                Ok(session) => agents::agent_in(conn, &session).await,
                Err(e) => Err(e),
            };
            match found {
                Ok(agent) => tool_result(json!(AgentJson::from(&agent)), false),
                Err(e) => refusal(m, &target, e),
            }
        }
        "start_agent" => start_agent(conn, m, args).await,
        "wait_for_agent" => {
            let secs = args.get("timeout_seconds").and_then(Value::as_u64);
            wait_for_agent(conn, m, &target, secs.unwrap_or(60).min(600)).await
        }
        "ask_agent" => {
            let question = args
                .get("question")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let asked = match agents::resolve(conn, &target).await {
                Ok(session) => {
                    agents::ask(conn, &session, question, Asker::Agent, ASK_TIMEOUT_SECS).await
                }
                Err(e) => Err(e),
            };
            match asked {
                Ok(answer) => tool_result(json!(AnswerJson::from(answer)), false),
                Err(e) => refusal(m, &target, e),
            }
        }
        _ => return None,
    })
}

async fn handle(
    conn: &mut Connection,
    paths: &crate::paths::StatePaths,
    m: &Messages,
    message: &Value,
) -> Option<Value> {
    let id = message.get("id")?.clone();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    Some(match method {
        "initialize" => {
            let version = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(PROTOCOL_VERSION);
            reply(
                &id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "weavr", "version": env!("CARGO_PKG_VERSION")}
                }),
            )
        }
        "ping" => reply(&id, json!({})),
        "tools/list" => reply(&id, json!({"tools": tools(&agents::startable(conn).await)})),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match call_tool(conn, paths, m, name, &args).await {
                Some(result) => reply(&id, result),
                None => error(&id, -32602, &format!("unknown tool: {name}")),
            }
        }
        _ => error(&id, -32601, &format!("unknown method: {method}")),
    })
}

/// Serves MCP on standard input and output until the client closes it.
pub(crate) async fn serve(
    mut conn: Connection,
    paths: &crate::paths::StatePaths,
    m: &Messages,
) -> Outcome {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    while let Some(line) = lines.next_line().await.map_err(|e| unexpected(m, e))? {
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            // Notifications (no id) get no reply.
            Ok(message) => handle(&mut conn, paths, m, &message).await,
            Err(_) => Some(error(&Value::Null, -32700, "parse error")),
        };
        if let Some(answer) = answer {
            out.write_all(format!("{answer}\n").as_bytes())
                .await
                .map_err(|e| unexpected(m, e))?;
            out.flush().await.map_err(|e| unexpected(m, e))?;
        }
    }
    Ok(())
}
