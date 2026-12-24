//! `weavr agents …` and `weavr ask` for a session of this computer.

use std::time::Duration;

use weavr_types::{AgentState, AnswerSource};

use super::{
    EXIT_TIMED_OUT, EXIT_UNEXPECTED, EXIT_UNREACHABLE, Failure, Outcome, call, core_failure,
    failure, print_json, printable, resolve_target, unexpected,
};
use crate::agents::{self, AgentJson, AnswerJson};
use crate::ipc::{Asker, Connection, FeatureView, Request, Response};
use crate::messages::Messages;
use crate::output::aligned;

pub(super) async fn agents_list(conn: &mut Connection, m: &Messages, json: bool) -> Outcome {
    let found = agents::list(conn)
        .await
        .map_err(|e| core_failure(m, "", e))?;
    if json {
        let items: Vec<AgentJson> = found.iter().map(AgentJson::from).collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&items).map_err(|e| unexpected(m, e))?
        );
        return Ok(());
    }
    if found.is_empty() {
        println!("{}", m.get("agents.none"));
        return Ok(());
    }
    let mut lines = vec![m.get("agents.header")];
    for a in &found {
        let state = match a.state {
            AgentState::Busy => "busy",
            AgentState::Blocked => "blocked",
            AgentState::Idle => "idle",
            AgentState::Unknown => "unknown",
        };
        lines.push(format!(
            "{}\t{}\t{}\t{}\t{}",
            a.session.alias,
            a.provider.name(),
            m.get(&format!("agents.state.{state}")),
            a.session.workspace.display(),
            a.conversation.as_deref().unwrap_or("-"),
        ));
    }
    println!("{}", aligned(&lines.join("\n")));
    Ok(())
}

/// `weavr agents wait`: until the agent has nothing to do or waits for a person.
pub(super) async fn agents_wait(
    conn: &mut Connection,
    m: &Messages,
    target: &str,
    json: bool,
    timeout: u64,
) -> Outcome {
    let session = resolve_target(conn, m, target).await?;
    let ended = agents::wait(conn, &session, Duration::from_secs(timeout))
        .await
        .map_err(|e| core_failure(m, target, e))?;
    let alias = [("alias", session.alias.as_str())];
    if json {
        print_json(&agents::WaitedJson::new(&session, ended), m)?;
    }
    match ended {
        agents::Waited::Idle | agents::Waited::Blocked if json => Ok(()),
        agents::Waited::Idle => {
            println!("{}", m.fmt("wait.idle", &alias));
            Ok(())
        }
        agents::Waited::Blocked => {
            println!("{}", m.fmt("wait.blocked", &alias));
            Ok(())
        }
        agents::Waited::Gone => Err(failure(EXIT_UNREACHABLE, m.fmt("wait.gone", &alias))),
        agents::Waited::Unknown => Err(failure(EXIT_TIMED_OUT, m.fmt("wait.unknown", &alias))),
        agents::Waited::Busy => Err(failure(EXIT_TIMED_OUT, m.fmt("wait.busy", &alias))),
    }
}

pub(super) async fn agents_features(
    conn: &mut Connection,
    m: &Messages,
    target: &str,
    json: bool,
) -> Outcome {
    let session = resolve_target(conn, m, target).await?;
    let (agent, table) = agents::features(conn, &session)
        .await
        .map_err(|e| core_failure(m, target, e))?;
    if json {
        let mut object = serde_json::Map::new();
        object.insert("provider".into(), serde_json::json!(agent.provider.id()));
        for FeatureView { feature, support } in &table {
            object.insert(
                serde_json::to_value(feature)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                serde_json::json!(support),
            );
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&object).map_err(|e| unexpected(m, e))?
        );
        return Ok(());
    }
    println!(
        "{}",
        m.fmt(
            "agents.features_title",
            &[
                ("provider", agent.provider.name()),
                ("alias", &agent.session.alias)
            ]
        )
    );
    for FeatureView { feature, support } in table {
        let feature = serde_json::to_value(feature)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        let support = serde_json::to_value(support)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        println!(
            "  {}: {}",
            m.get(&format!("feature.{feature}")),
            m.get(&format!("support.{support}"))
        );
    }
    Ok(())
}

/// What the service answers to a request about a tool as JSON.
async fn about_agent(
    conn: &mut Connection,
    m: &Messages,
    request: Request,
) -> Result<serde_json::Value, Failure> {
    match call(conn, m, request).await? {
        Response::Json { value } => Ok(value),
        Response::Error { code } => Err(match code.as_str() {
            "unsupported_request" | "invalid_request" => {
                failure(EXIT_UNEXPECTED, m.get("error.older_service"))
            }
            "unknown_tool" => failure(EXIT_UNREACHABLE, m.get("error.unknown_tool")),
            _ => unexpected(m, code),
        }),
        other => Err(unexpected(m, format!("{other:?}"))),
    }
}

/// `weavr agents explain`: which rule says what the agent does, for whoever writes a template.
pub(super) async fn agents_explain(
    conn: &mut Connection,
    m: &Messages,
    target: &str,
    json: bool,
) -> Outcome {
    let session = resolve_target(conn, m, target).await?;
    let target = session.id;
    let value = about_agent(conn, m, Request::AgentExplain { target }).await?;
    if json {
        return print_json(&value, m);
    }
    for line in explained(&value, m) {
        println!("{}", printable(&line));
    }
    Ok(())
}

fn explained(value: &serde_json::Value, m: &Messages) -> Vec<String> {
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_owned();
    let list = |v: &serde_json::Value, of: &dyn Fn(&serde_json::Value) -> String| {
        let items: Vec<String> = v.as_array().into_iter().flatten().map(of).collect();
        items.join(", ")
    };
    let mut lines = Vec::new();
    let mut say = |key: &str, args: &[(&str, &str)]| lines.push(m.fmt(key, args));
    if value["tool"].is_null() {
        let programs = list(&value["programs"], &text);
        say("explain.no_tool", &[("programs", &programs)]);
    } else {
        say("explain.tool", &[("tool", &text(&value["name"]))]);
        match value["template"].as_str() {
            Some(file) => say("explain.own_template", &[("file", file)]),
            None => say("explain.built_in", &[("tool", &text(&value["tool"]))]),
        }
        let stage = value["stage"].as_str().unwrap_or("unknown");
        say(
            "explain.stage",
            &[("stage", &m.get(&format!("explain.stage.{stage}")))],
        );
        let number = value["rule"]["number"].to_string();
        match value["rule"]["words"].as_str() {
            Some(words) => say("explain.rule", &[("number", &number), ("words", words)]),
            None => say("explain.no_rule", &[]),
        }
        say(&format!("explain.input.{}", text(&value["input"])), &[]);
        let child = |c: &serde_json::Value| match c["name"].as_str() {
            Some(name) => format!("{} ({name})", text(&c["kind"])),
            None => text(&c["kind"]),
        };
        match value["background"].as_array() {
            None => say("explain.background.unseen", &[]),
            Some(b) if b.is_empty() => say("explain.background.none", &[]),
            Some(_) => {
                let work = list(&value["background"], &child);
                say("explain.background", &[("work", &work)]);
            }
        }
    }
    if let Some(said) = value["says"].as_str() {
        say(&format!("explain.says.{said}"), &[]);
    }
    for broken in value["broken"].as_array().into_iter().flatten() {
        let (file, reason) = (text(&broken["file"]), text(&broken["reason"]));
        say("explain.broken", &[("file", &file), ("reason", &reason)]);
    }
    lines
}

/// `weavr agents template`: the text alone on stdout, so that it can be written to a file.
pub(super) async fn agents_template(conn: &mut Connection, m: &Messages, tool: &str) -> Outcome {
    let tool = tool.to_owned();
    let value = about_agent(conn, m, Request::AgentTemplate { tool }).await?;
    print!("{}", value["text"].as_str().unwrap_or_default());
    let file = value["file"].as_str().unwrap_or_default();
    eprintln!("{}", m.fmt("template.place", &[("file", file)]));
    Ok(())
}

pub(super) async fn ask_agent(
    conn: &mut Connection,
    m: &Messages,
    target: &str,
    question: &str,
    json: bool,
    timeout: u64,
) -> Outcome {
    let session = resolve_target(conn, m, target).await?;
    let answer = agents::ask(conn, &session, question, Asker::Owner, timeout)
        .await
        .map_err(|e| core_failure(m, target, e))?;
    if json {
        return print_json(&AnswerJson::from(answer), m);
    }
    println!("{}", answer.text);
    let source = match answer.source {
        AnswerSource::LiveSession => "ask.source.live_session",
        AnswerSource::SeparateCall => "ask.source.separate_call",
    };
    eprintln!("{}", m.get(source));
    Ok(())
}
