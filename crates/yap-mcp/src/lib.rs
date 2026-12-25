//! The stdio MCP server an agent starts with `yap mcp`. Three tools (`speak`, `unsay`,
//! `voice_status`), and the skill as the server's instructions. It holds no state of its own: every line goes to the
//! local yap server, which owns the one queue for the whole Mac.
//!
//! Messages are newline-delimited JSON-RPC 2.0 on stdin and stdout. Nothing else may be
//! written to stdout; logs go to stderr.

use std::future::Future;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use yap_core::skill::{SPEAK_DESCRIPTION, STATUS_DESCRIPTION, UNSAY_DESCRIPTION};

/// Protocol versions this server speaks, newest first.
const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Why the yap server didn't do what was asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    Failed(String),
    /// Only the user can fix it, in yap settings (no key, no voice, a key the service
    /// rejected): trying again won't help until they do.
    UserMustFix(String),
    /// The user quit yap, and it stays closed until they open it.
    UserQuit,
}

/// All an agent hears from yap when another agent started it, in place of the skill and as
/// the answer to every tool. Facts, not orders: agents distrust orders in a tool's result.
const BACKGROUND: &str = "Another agent started you, and that agent talks to the user, so yap \
stays silent in this session. What you put in your result reaches it.";

/// What the MCP server needs from the rest of yap.
pub trait Backend {
    /// The skill for the settings in force now.
    fn skill(&self) -> impl Future<Output = String> + Send;
    /// What that skill tells the session, for yap to compare with later. It is only kept
    /// and handed back.
    fn known(&self) -> impl Future<Output = Value> + Send;
    /// POST `body` to the local yap server's `path` (starting yap if needed) and return
    /// its answer.
    fn post(&self, path: &str, body: Value) -> impl Future<Output = Result<Value, Refusal>> + Send;
    /// An agent session started: get a connection to the voice service ready.
    fn warm(&self) -> impl Future<Output = ()> + Send;
}

/// Who this session is. Never holds anything the agent said.
#[derive(Debug, Clone)]
pub struct Session {
    pub id: String,
    /// The folder the agent started yap in, e.g. "yap".
    pub project: Option<String>,
    /// Another agent started this one: it reports to that agent, not to the user.
    pub background: bool,
}

impl Session {
    pub fn current(background: bool) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let project = std::env::current_dir().ok().and_then(|d| {
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
            // Started from the home folder or `/` means no project to name.
            if Some(&d) == home.as_ref() || d.parent().is_none() {
                return None;
            }
            d.file_name().map(|n| n.to_string_lossy().into_owned())
        });
        Self {
            id: format!("{}-{nanos}", std::process::id()),
            project,
            background,
        }
    }
}

/// The name people know an agent by, from the name it gives in the MCP handshake.
pub fn display_name(client: &str) -> String {
    let c = client.to_ascii_lowercase();
    let known = [
        ("claude-code", "Claude Code"),
        ("claude-ai", "Claude"),
        ("claude", "Claude"),
        ("codex", "Codex"),
        ("cursor", "Grok Build"),
        ("grok", "Grok Build"),
        ("gemini", "Gemini CLI"),
        ("antigravity", "Antigravity"),
        ("windsurf", "Windsurf"),
        ("devin", "Devin"),
        ("opencode", "OpenCode"),
        ("copilot", "Copilot"),
        ("visual studio code", "VS Code"),
        ("kiro", "Kiro"),
        ("amp", "Amp"),
    ];
    for (prefix, name) in known {
        if c.starts_with(prefix) {
            return name.to_string();
        }
    }
    if client.trim().is_empty() {
        "Agent".into()
    } else {
        client.trim().to_string()
    }
}

/// Serve until stdin closes.
pub async fn serve<B: Backend>(
    backend: B,
    session: Session,
    input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> std::io::Result<()> {
    let mut lines = BufReader::new(input).lines();
    let mut state = State::default();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let mut replies = Vec::new();
                for msg in batch {
                    if let Some(r) = handle(&backend, &session, &mut state, msg).await {
                        replies.push(r);
                    }
                }
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            Ok(msg) => handle(&backend, &session, &mut state, msg).await,
            Err(e) => Some(failure(Value::Null, -32700, &format!("parse error: {e}"))),
        };
        if let Some(r) = reply {
            let mut text = serde_json::to_string(&r).unwrap_or_default();
            text.push('\n');
            output.write_all(text.as_bytes()).await?;
            output.flush().await?;
        }
    }
    Ok(())
}

/// What one session remembers between messages. Never anything the agent said.
struct State {
    agent: String,
    /// What yap has told this session, so it can tell it what changes later.
    known: Value,
}

impl Default for State {
    fn default() -> Self {
        State {
            agent: "Agent".into(),
            known: Value::Null,
        }
    }
}

async fn handle<B: Backend>(
    backend: &B,
    session: &Session,
    state: &mut State,
    msg: Value,
) -> Option<Value> {
    let method = msg["method"].as_str().unwrap_or_default();
    // Notifications and replies to us carry no id and get no answer.
    let id = msg.get("id").cloned()?;
    let params = &msg["params"];
    let result = match method {
        "initialize" => {
            state.agent = display_name(params["clientInfo"]["name"].as_str().unwrap_or_default());
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            let version = VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&VERSIONS[0]);
            let instructions = if session.background {
                BACKGROUND.to_string()
            } else {
                state.known = backend.known().await;
                backend.warm().await;
                backend.skill().await
            };
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "yap", "title": "yap", "version": yap_core::VERSION },
                "instructions": instructions,
            })
        }
        "ping" => json!({}),
        "tools/list" if session.background => {
            // Still there to be found, since the agent's own instructions may mention it.
            let mut speak = speak_tool();
            speak["description"] = json!(BACKGROUND);
            json!({ "tools": [speak] })
        }
        "tools/list" => json!({ "tools": [speak_tool(), unsay_tool(), status_tool()] }),
        "tools/call" if session.background => tool_text(BACKGROUND, false),
        "tools/call" => {
            let args = &params["arguments"];
            match params["name"].as_str().unwrap_or_default() {
                "speak" => call_speak(backend, session, state, args).await,
                "unsay" => call_unsay(backend, session, &state.agent, args).await,
                "voice_status" => call_status(backend, session, &state.agent).await,
                _ => return Some(failure(id, -32602, "unknown tool")),
            }
        }
        _ => return Some(failure(id, -32601, "method not found")),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn failure(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn speak_tool() -> Value {
    json!({
        "name": "speak",
        "title": "Speak out loud",
        "description": SPEAK_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "properties": {
                "text": {
                    "type": "string",
                    "description": "What to say, the way you would say it out loud, not the way you would write it."
                },
                "kind": {
                    "type": "string",
                    "enum": ["result", "question", "update"],
                    "description": "question when you need an answer (goes first), update for progress (dropped if it waits too long), result otherwise."
                },
                "style": {
                    "type": "string",
                    "description": "Optional tone for the whole line, e.g. \"calm\". Rarely needed; only some voices use it."
                },
                "replaces": {
                    "type": "string",
                    "description": "Optional. The id of one of your lines (e.g. \"12\") that this line replaces: it takes that line's place in the queue, or cuts it off if it is playing. \"all\" replaces everything of yours still playing or waiting."
                }
            },
            "required": ["text"]
        },
        "annotations": annotations(false)
    })
}

fn unsay_tool() -> Value {
    json!({
        "name": "unsay",
        "title": "Take back lines",
        "description": UNSAY_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "Optional. The id of one of your lines, e.g. \"12\". Leave out to take back all of yours."
                }
            }
        },
        "annotations": annotations(false)
    })
}

fn status_tool() -> Value {
    json!({
        "name": "voice_status",
        "title": "Voice status",
        "description": STATUS_DESCRIPTION,
        "inputSchema": { "type": "object", "properties": {} },
        "annotations": annotations(true)
    })
}

fn annotations(read_only: bool) -> Value {
    json!({
        "readOnlyHint": read_only,
        "destructiveHint": false,
        "idempotentHint": read_only,
        "openWorldHint": false
    })
}

/// Who is calling, as the yap server wants it.
fn caller(session: &Session, agent: &str) -> Value {
    json!({ "agent": agent, "session": session.id, "project": session.project })
}

/// A line id given as a number or a string of digits.
fn line_id(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn tool_text(text: &str, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

async fn call_speak<B: Backend>(
    backend: &B,
    session: &Session,
    state: &mut State,
    args: &Value,
) -> Value {
    let Some(text) = args["text"].as_str().filter(|t| !t.trim().is_empty()) else {
        return tool_text("Nothing to say: text is empty.", true);
    };
    let kind = match args["kind"].as_str() {
        None | Some("result") => "result",
        Some("question") => "question",
        Some("update") => "update",
        Some(other) => {
            return tool_text(
                &format!("Unknown kind \"{other}\". Use result, question or update."),
                true,
            );
        }
    };
    let replaces = match &args["replaces"] {
        Value::Null => Value::Null,
        Value::String(s) if s.trim().eq_ignore_ascii_case("all") => json!("all"),
        v => match line_id(v) {
            Some(id) => json!(id),
            None => {
                return tool_text("replaces is a line id like \"12\", or \"all\".", true);
            }
        },
    };
    // Older agents may still send interrupt.
    let replaces = if replaces.is_null() && args["interrupt"].as_bool() == Some(true) {
        json!("all")
    } else {
        replaces
    };
    let mut body = caller(session, &state.agent);
    body["text"] = json!(text);
    body["style"] = json!(args["style"].as_str());
    body["kind"] = json!(kind);
    body["replaces"] = replaces;
    body["known"] = state.known.clone();
    match backend.post("/api/say", body).await {
        Ok(said) => {
            let mut out = describe(&said);
            // Something it was told when the session started has changed since.
            if let Some(news) = said["news"]["text"].as_str() {
                out.push_str("\n\n");
                out.push_str(news);
                state.known = said["news"]["known"].clone();
            }
            tool_text(&out, false)
        }
        Err(r) => refused(&r),
    }
}

/// A speak that yap refused, with what the agent should do about it.
fn refused(r: &Refusal) -> Value {
    match r {
        Refusal::Failed(message) => tool_text(&format!("Not spoken: {message}"), true),
        Refusal::UserMustFix(message) => tool_text(
            &format!(
                "Not spoken: {message} Only the user can fix this. Don't call speak again \
                 in this session unless they say it's fixed; if it matters, mention it once in text."
            ),
            true,
        ),
        // Their choice, like sound off, and not an error.
        Refusal::UserQuit => tool_text(
            "Not spoken: the user has quit yap. Say it in text instead.",
            false,
        ),
    }
}

/// `unsay` or `voice_status` that yap refused.
fn failed(what: &str, r: &Refusal) -> Value {
    match r {
        Refusal::Failed(message) | Refusal::UserMustFix(message) => {
            tool_text(&format!("{what}: {message}"), true)
        }
        Refusal::UserQuit => tool_text(
            "The user has quit yap: nothing is playing or waiting.",
            false,
        ),
    }
}

async fn call_unsay<B: Backend>(
    backend: &B,
    session: &Session,
    agent: &str,
    args: &Value,
) -> Value {
    let mut body = caller(session, agent);
    match &args["id"] {
        Value::Null => {}
        Value::String(s) if s.trim().is_empty() || s.trim().eq_ignore_ascii_case("all") => {}
        v => match line_id(v) {
            Some(id) => body["id"] = json!(id),
            None => return tool_text("id is a line id like \"12\".", true),
        },
    }
    match backend.post("/api/unsay", body).await {
        Ok(v) => tool_text(&describe_unsaid(&v), false),
        Err(r) => failed("Couldn't take it back", &r),
    }
}

async fn call_status<B: Backend>(backend: &B, session: &Session, agent: &str) -> Value {
    match backend.post("/api/session", caller(session, agent)).await {
        Ok(v) => tool_text(&describe_outlook(&v), false),
        Err(r) => failed("Couldn't reach yap", &r),
    }
}

/// Tell the agent what actually happened, in a sentence or two.
pub fn describe(said: &Value) -> String {
    if said["status"] == "sound_off" {
        return "Not spoken: the user has turned sound off. Say it in text instead.".into();
    }
    let id = said["id"].as_u64().unwrap_or_default();
    let ahead = said["ahead"].as_u64().unwrap_or(0);
    let mut out = match (ahead, said["behind"].as_str()) {
        (0, _) => format!("Line {id} is playing now."),
        (n, Some(who)) => format!("Line {id} is queued behind {who} ({} ahead).", lines(n)),
        (n, None) => format!(
            "Line {id} is queued after your own lines ({} ahead).",
            lines(n)
        ),
    };
    match said["others_waiting"].as_u64().unwrap_or(0) {
        0 => {}
        1 => out.push_str(" 1 other agent is waiting to speak."),
        n => out.push_str(&format!(" {n} other agents are waiting to speak.")),
    }
    match said["since_last"].as_array().filter(|r| !r.is_empty()) {
        Some(reports) => {
            out.push(' ');
            out.push_str(&describe_reports(reports));
        }
        None if said["you_were_stopped"].as_bool().unwrap_or(false) => {
            out.push_str(" The user stopped your last line.");
        }
        None => {}
    }
    out
}

/// What became of earlier lines, in a sentence each.
pub fn describe_reports(reports: &[Value]) -> String {
    let heard: Vec<u64> = reports
        .iter()
        .filter(|r| r["fate"] == "heard")
        .filter_map(|r| r["id"].as_u64())
        .collect();
    let mut out = Vec::new();
    if !heard.is_empty() {
        out.push(format!("Heard: {}.", ids(&heard)));
    }
    for r in reports {
        let id = r["id"].as_u64().unwrap_or_default();
        out.push(match r["fate"].as_str().unwrap_or_default() {
            "heard" => continue,
            "stopped_by_user" if r["while_playing"] == true => {
                format!("The user stopped line {id} while it played.")
            }
            "stopped_by_user" => format!("The user cleared line {id} before it played."),
            "withdrawn" => format!("Line {id} was taken back."),
            "replaced" => format!("Line {id} was replaced by your newer update."),
            "stale" => format!("Line {id} waited too long and wasn't said."),
            "failed" => format!(
                "Line {id} failed: {}",
                r["message"].as_str().unwrap_or("unknown error")
            ),
            other => format!("Line {id}: {other}."),
        });
    }
    out.join(" ")
}

pub fn describe_unsaid(v: &Value) -> String {
    let withdrawn: Vec<u64> = v["withdrawn"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();
    if withdrawn.is_empty() {
        return "Nothing to take back: those lines were already heard or gone.".into();
    }
    let mut out = format!("Took back {}.", ids(&withdrawn));
    if let Some(cut) = v["cut_off"].as_u64() {
        out.push_str(&format!(" Line {cut} was cut off while it played."));
    }
    out
}

pub fn describe_outlook(v: &Value) -> String {
    let mut out = Vec::new();
    if v["sound"] == false {
        out.push("Sound is off: nothing you say will be heard.".to_string());
    }
    let p = &v["playing"];
    out.push(if p.is_null() {
        "Nothing is playing.".to_string()
    } else if p["yours"] == true {
        format!(
            "Playing now: your line {} ({}, {}s in): \"{}\"",
            p["id"],
            p["kind"].as_str().unwrap_or("result"),
            p["secs"],
            clip(p["text"].as_str().unwrap_or_default())
        )
    } else {
        format!(
            "Playing now: {} ({}).",
            p["who"].as_str().unwrap_or("another agent"),
            p["kind"].as_str().unwrap_or("result")
        )
    });
    if let Some(yours) = v["yours"].as_array().filter(|y| !y.is_empty()) {
        out.push("Your lines waiting:".into());
        for w in yours {
            out.push(format!(
                "- line {} ({}, {} ahead, waited {}s): \"{}\"",
                w["id"],
                w["kind"].as_str().unwrap_or("result"),
                w["ahead"],
                w["waited_secs"],
                clip(w["text"].as_str().unwrap_or_default())
            ));
        }
    }
    if let Some(others) = v["others"].as_array().filter(|o| !o.is_empty()) {
        let list: Vec<String> = others
            .iter()
            .map(|o| {
                let n = o["lines"].as_u64().unwrap_or(0);
                match o["questions"].as_u64().unwrap_or(0) {
                    0 => format!("{} ({})", o["who"].as_str().unwrap_or("?"), lines(n)),
                    q => format!(
                        "{} ({}, {q} a question)",
                        o["who"].as_str().unwrap_or("?"),
                        lines(n)
                    ),
                }
            })
            .collect();
        out.push(format!("Also waiting: {}.", list.join("; ")));
    }
    if let Some(reports) = v["since_last"].as_array().filter(|r| !r.is_empty()) {
        out.push(format!(
            "Since you last asked: {}",
            describe_reports(reports)
        ));
    }
    if let Some(s) = v["user_stopped_secs_ago"].as_u64() {
        out.push(format!("The user pressed stop {s}s ago."));
    }
    out.join("\n")
}

/// Long lines are cut short when shown back: the agent wrote them and knows the rest.
fn clip(text: &str) -> String {
    const MAX: usize = 100;
    match text.char_indices().nth(MAX) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
    }
}

/// "line 12", "lines 12 and 13", "lines 12, 13 and 14".
fn ids(ids: &[u64]) -> String {
    let s: Vec<String> = ids.iter().map(u64::to_string).collect();
    match s.as_slice() {
        [one] => format!("line {one}"),
        [rest @ .., last] => format!("lines {} and {last}", rest.join(", ")),
        [] => String::new(),
    }
}

fn lines(n: u64) -> String {
    if n == 1 {
        "1 line".into()
    } else {
        format!("{n} lines")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Fake {
        /// Every (path, body) posted.
        posted: Arc<Mutex<Vec<(String, Value)>>>,
        answer: Option<Value>,
        refusal: Option<Refusal>,
        warmed: Arc<Mutex<bool>>,
        /// What the session knows after the news. The yap it talks to has none for it then.
        news: Option<Value>,
    }

    impl Backend for Fake {
        async fn skill(&self) -> String {
            "# You have a voice now".into()
        }
        async fn known(&self) -> Value {
            json!("old")
        }
        async fn post(&self, path: &str, body: Value) -> Result<Value, Refusal> {
            let known = body["known"].clone();
            self.posted.lock().unwrap().push((path.to_string(), body));
            let mut answer = self.answer.clone();
            if let (Some(a), Some(new)) = (&mut answer, &self.news)
                && known != *new
            {
                a["news"] = json!({ "text": "Your voice changed.", "known": new });
            }
            answer.ok_or_else(|| self.refusal.clone().expect("an answer or a refusal"))
        }
        async fn warm(&self) {
            *self.warmed.lock().unwrap() = true;
        }
    }

    fn answering(answer: Value) -> Fake {
        Fake {
            answer: Some(answer),
            ..Fake::default()
        }
    }

    fn refusing(refusal: Refusal) -> Fake {
        Fake {
            refusal: Some(refusal),
            ..Fake::default()
        }
    }

    async fn talk(backend: Fake, messages: &[Value]) -> Vec<Value> {
        talk_as(false, backend, messages).await
    }

    async fn talk_as(background: bool, backend: Fake, messages: &[Value]) -> Vec<Value> {
        let input: String = messages.iter().map(|m| format!("{m}\n")).collect();
        let mut out = Vec::new();
        let session = Session {
            id: "s1".into(),
            project: Some("yap".into()),
            background,
        };
        serve(backend, session, input.as_bytes(), &mut out)
            .await
            .unwrap();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn init() -> Value {
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-06-18","capabilities":{},
            "clientInfo":{"name":"claude-code","version":"2.1"}}})
    }

    fn call(name: &str, arguments: Value) -> Value {
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name": name, "arguments": arguments}})
    }

    /// The text of the one tool call's result, and the (path, body) it posted.
    async fn one_call(fake: Fake, name: &str, arguments: Value) -> (String, (String, Value)) {
        let posted = fake.posted.clone();
        let replies = talk(fake, &[init(), call(name, arguments)]).await;
        let result = &replies[1]["result"];
        assert_eq!(result["isError"], false, "{result}");
        let text = result["content"][0]["text"].as_str().unwrap().to_string();
        let sent = posted.lock().unwrap()[0].clone();
        (text, sent)
    }

    #[tokio::test]
    async fn handshake_lists_the_tools_and_sends_the_skill() {
        let replies = talk(
            Fake::default(),
            &[
                init(),
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
                json!({"jsonrpc":"2.0","id":3,"method":"nope"}),
            ],
        )
        .await;
        assert_eq!(replies.len(), 3, "notifications get no reply");
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(
            replies[0]["result"]["instructions"],
            "# You have a voice now"
        );
        let tools: Vec<&str> = replies[1]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(tools, yap_core::skill::TOOLS);
        assert_eq!(replies[2]["error"]["code"], -32601);
    }

    #[tokio::test]
    async fn speak_sends_who_and_what_kind_and_reports_the_queue() {
        let fake = answering(
            json!({"status":"queued","id":7,"ahead":2,"behind":"Codex · web",
            "others_waiting":2,"you_were_stopped":true,"since_last":[
                {"id":4,"fate":"heard"},{"id":5,"fate":"heard"},
                {"id":6,"fate":"stopped_by_user","while_playing":true}]}),
        );
        let (text, (path, body)) = one_call(
            fake,
            "speak",
            json!({"text":"Is it ok to ship?","kind":"question","replaces":"3"}),
        )
        .await;
        assert_eq!(
            text,
            "Line 7 is queued behind Codex · web (2 lines ahead). 2 other agents are waiting \
             to speak. Heard: lines 4 and 5. The user stopped line 6 while it played."
        );
        assert_eq!(path, "/api/say");
        assert_eq!(body["agent"], "Claude Code");
        assert_eq!(body["session"], "s1");
        assert_eq!(body["project"], "yap");
        assert_eq!(body["kind"], "question");
        assert_eq!(body["replaces"], 3);
    }

    #[tokio::test]
    async fn interrupt_from_older_agents_still_replaces_everything() {
        let fake = answering(json!({"status":"queued","id":1,"ahead":0,"others_waiting":0}));
        let (text, (_, body)) =
            one_call(fake, "speak", json!({"text":"no wait","interrupt":true})).await;
        assert_eq!(text, "Line 1 is playing now.");
        assert_eq!(body["replaces"], "all");
    }

    #[tokio::test]
    async fn unsay_takes_back_one_line_or_all() {
        let fake = answering(json!({"withdrawn":[3,4],"cut_off":3}));
        let (text, (path, body)) = one_call(fake, "unsay", json!({})).await;
        assert_eq!(path, "/api/unsay");
        assert!(body.get("id").is_none());
        assert_eq!(
            text,
            "Took back lines 3 and 4. Line 3 was cut off while it played."
        );
        let fake = answering(json!({"withdrawn":[]}));
        let (text, (_, body)) = one_call(fake, "unsay", json!({"id":"9"})).await;
        assert_eq!(body["id"], 9);
        assert_eq!(
            text,
            "Nothing to take back: those lines were already heard or gone."
        );
    }

    #[tokio::test]
    async fn voice_status_reads_like_a_glance() {
        let fake = answering(json!({
            "sound": true,
            "playing": {"who":"Codex · web","kind":"question","yours":false,"secs":3},
            "yours": [{"id":12,"text":"The build passed.","kind":"result","ahead":2,"waited_secs":5}],
            "others": [{"who":"Codex · web","lines":2,"questions":1}],
            "since_last": [{"id":10,"fate":"stale"}],
            "user_stopped_secs_ago": 40
        }));
        let (text, (path, body)) = one_call(fake, "voice_status", json!({})).await;
        assert_eq!(path, "/api/session");
        assert_eq!(body["session"], "s1");
        assert_eq!(
            text,
            "Playing now: Codex · web (question).\n\
             Your lines waiting:\n\
             - line 12 (result, 2 ahead, waited 5s): \"The build passed.\"\n\
             Also waiting: Codex · web (2 lines, 1 a question).\n\
             Since you last asked: Line 10 waited too long and wasn't said.\n\
             The user pressed stop 40s ago."
        );
    }

    #[tokio::test]
    async fn failures_come_back_as_tool_errors() {
        let replies = talk(
            refusing(Refusal::UserMustFix(
                "No ElevenLabs key yet. Add one in yap settings.".into(),
            )),
            &[
                init(),
                call("speak", json!({"text":"hi"})),
                call("speak", json!({"text":"hi","kind":"shout"})),
                call("speak", json!({"text":"hi","replaces":"the last one"})),
            ],
        )
        .await;
        assert_eq!(replies[1]["result"]["isError"], true);
        let text = replies[1]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.starts_with("Not spoken: No ElevenLabs key yet. Add one in yap settings."),
            "{text}"
        );
        // Only the user can fix a missing key, so the agent is told to stop trying.
        assert!(text.contains("Don't call speak again"), "{text}");
        assert_eq!(replies[2]["result"]["isError"], true);
        assert_eq!(replies[3]["result"]["isError"], true);
    }

    #[test]
    fn other_refusals_dont_tell_the_agent_to_give_up() {
        let said = refused(&Refusal::Failed(
            "Couldn't reach OpenRouter: timed out".into(),
        ));
        assert_eq!(
            said["content"][0]["text"],
            "Not spoken: Couldn't reach OpenRouter: timed out"
        );
        assert_eq!(said["isError"], true);
    }

    #[tokio::test]
    async fn a_yap_the_user_quit_is_not_an_error() {
        for (tool, want) in [
            ("speak", "Say it in text instead"),
            ("unsay", "quit yap"),
            ("voice_status", "quit yap"),
        ] {
            let args = json!({ "text": "hi" });
            let (text, _) = one_call(refusing(Refusal::UserQuit), tool, args).await;
            assert!(text.contains(want), "{text}");
        }
    }

    #[tokio::test]
    async fn an_agent_started_by_another_stays_silent() {
        let fake = answering(json!({"status":"queued","id":7,"ahead":0}));
        let (posted, warmed) = (fake.posted.clone(), fake.warmed.clone());
        let list = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"});
        let say = || call("speak", json!({"text":"hi"}));
        let messages = [init(), list, say(), call("voice_status", json!({}))];
        let replies = talk_as(true, fake, &messages).await;
        assert_eq!(replies[0]["result"]["instructions"], BACKGROUND);
        let tools = replies[1]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["description"], BACKGROUND);
        for r in &replies[2..] {
            assert_eq!(r["result"]["isError"], false);
            assert_eq!(r["result"]["content"][0]["text"], BACKGROUND);
        }
        // yap itself isn't asked for anything, or even started.
        assert!(posted.lock().unwrap().is_empty());
        assert!(!*warmed.lock().unwrap());
    }

    #[tokio::test]
    async fn news_is_passed_on_once() {
        let fake = Fake {
            answer: Some(json!({"status":"queued","id":7,"ahead":0})),
            news: Some(json!({"changes": 1})),
            ..Fake::default()
        };
        let posted = fake.posted.clone();
        let say = || call("speak", json!({"text":"hi"}));
        let replies = talk(fake, &[init(), say(), say()]).await;
        let text = |i: usize| replies[i]["result"]["content"][0]["text"].clone();
        assert_eq!(text(1), "Line 7 is playing now.\n\nYour voice changed.");
        assert_eq!(text(2), "Line 7 is playing now.");
        let posted = posted.lock().unwrap();
        assert_eq!(posted[0].1["known"], "old");
        assert_eq!(posted[1].1["known"], json!({"changes": 1}));
    }

    #[test]
    fn short_answers() {
        assert_eq!(
            describe(&json!({"status":"queued","id":2,"ahead":0,"others_waiting":0})),
            "Line 2 is playing now."
        );
        assert_eq!(
            describe(&json!({"status":"sound_off"})),
            "Not spoken: the user has turned sound off. Say it in text instead."
        );
        assert_eq!(clip(&"字".repeat(150)).chars().count(), 101);
        assert_eq!(ids(&[1, 2, 3]), "lines 1, 2 and 3");
        assert_eq!(display_name("codex-mcp-client"), "Codex");
        assert_eq!(display_name("some-new-agent"), "some-new-agent");
    }
}
