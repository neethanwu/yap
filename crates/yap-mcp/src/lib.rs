//! The stdio MCP server an agent starts with `yap mcp`. One tool, `speak`, and the skill
//! as the server's instructions. It holds no state of its own: every line goes to the
//! local yap server, which owns the one queue for the whole Mac.
//!
//! Messages are newline-delimited JSON-RPC 2.0 on stdin and stdout. Nothing else may be
//! written to stdout; logs go to stderr.

use std::future::Future;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use yap_core::skill::SPEAK_DESCRIPTION;

/// Protocol versions this server speaks, newest first.
const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// What the MCP server needs from the rest of yap.
pub trait Backend {
    /// The skill for the settings in force now.
    fn skill(&self) -> impl Future<Output = String> + Send;
    /// Send a line to `POST /api/say` (starting yap if needed) and return its answer.
    fn say(&self, body: Value) -> impl Future<Output = Result<Value, String>> + Send;
    /// An agent session started: get a connection to the voice service ready.
    fn warm(&self) -> impl Future<Output = ()> + Send;
}

/// Who this session is. Never holds anything the agent said.
#[derive(Debug, Clone)]
pub struct Session {
    pub id: String,
    /// The folder the agent started yap in, e.g. "yap".
    pub project: Option<String>,
}

impl Session {
    pub fn current() -> Self {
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
        ("cursor", "Cursor"),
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
    let mut agent = "Agent".to_string();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let mut replies = Vec::new();
                for msg in batch {
                    if let Some(r) = handle(&backend, &session, &mut agent, msg).await {
                        replies.push(r);
                    }
                }
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            Ok(msg) => handle(&backend, &session, &mut agent, msg).await,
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

async fn handle<B: Backend>(
    backend: &B,
    session: &Session,
    agent: &mut String,
    msg: Value,
) -> Option<Value> {
    let method = msg["method"].as_str().unwrap_or_default();
    // Notifications and replies to us carry no id and get no answer.
    let id = msg.get("id").cloned()?;
    let params = &msg["params"];
    let result = match method {
        "initialize" => {
            *agent = display_name(params["clientInfo"]["name"].as_str().unwrap_or_default());
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            let version = VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&VERSIONS[0]);
            backend.warm().await;
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "yap", "title": "yap", "version": yap_core::VERSION },
                "instructions": backend.skill().await,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": [speak_tool()] }),
        "tools/call" => {
            if params["name"] != "speak" {
                return Some(failure(id, -32602, "unknown tool"));
            }
            call_speak(backend, session, agent, &params["arguments"]).await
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
                    "description": "What to say, written for the ear. May use the markup your voice understands."
                },
                "kind": {
                    "type": "string",
                    "enum": ["result", "question", "update"],
                    "description": "question when you need an answer (goes first), update for progress (dropped if it waits too long), result otherwise."
                },
                "style": {
                    "type": "string",
                    "description": "Optional tone for the whole line, e.g. \"calm\". Only some voices use it."
                },
                "interrupt": {
                    "type": "boolean",
                    "description": "Cut off your own line that is playing, and your queued lines, to correct yourself."
                }
            },
            "required": ["text"]
        },
        "annotations": {
            "readOnlyHint": false,
            "destructiveHint": false,
            "idempotentHint": false,
            "openWorldHint": false
        }
    })
}

fn tool_text(text: &str, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

async fn call_speak<B: Backend>(
    backend: &B,
    session: &Session,
    agent: &str,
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
    let body = json!({
        "text": text,
        "style": args["style"].as_str(),
        "kind": kind,
        "interrupt": args["interrupt"].as_bool().unwrap_or(false),
        "agent": agent,
        "session": session.id,
        "project": session.project,
    });
    match backend.say(body).await {
        Ok(said) => tool_text(&describe(&said), false),
        Err(e) => tool_text(&format!("Not spoken: {e}"), true),
    }
}

/// Tell the agent what actually happened, in a sentence or two.
pub fn describe(said: &Value) -> String {
    if said["status"] == "sound_off" {
        return "Not spoken: the user has turned sound off. Say it in text instead.".into();
    }
    let ahead = said["ahead"].as_u64().unwrap_or(0);
    let mut out = match (ahead, said["behind"].as_str()) {
        (0, _) => "Speaking now.".to_string(),
        (n, Some(who)) => format!("Queued behind {who} ({} ahead).", lines(n)),
        (n, None) => format!("Queued after your own lines ({} ahead).", lines(n)),
    };
    match said["others_waiting"].as_u64().unwrap_or(0) {
        0 => {}
        1 => out.push_str(" 1 other agent is waiting to speak."),
        n => out.push_str(&format!(" {n} other agents are waiting to speak.")),
    }
    if said["you_were_stopped"].as_bool().unwrap_or(false) {
        out.push_str(" The user stopped your last line.");
    }
    out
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
        said: Arc<Mutex<Vec<Value>>>,
        answer: Option<Value>,
    }

    impl Backend for Fake {
        async fn skill(&self) -> String {
            "# You have a voice now".into()
        }
        async fn say(&self, body: Value) -> Result<Value, String> {
            self.said.lock().unwrap().push(body);
            self.answer
                .clone()
                .ok_or_else(|| "No ElevenLabs key yet. Add one in yap settings.".to_string())
        }
        async fn warm(&self) {}
    }

    async fn talk(backend: Fake, messages: &[Value]) -> Vec<Value> {
        let input: String = messages.iter().map(|m| format!("{m}\n")).collect();
        let mut out = Vec::new();
        let session = Session {
            id: "s1".into(),
            project: Some("yap".into()),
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

    #[tokio::test]
    async fn handshake_lists_one_tool_and_sends_the_skill() {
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
        let tools = replies[1]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["name"], "speak");
        assert_eq!(replies[2]["error"]["code"], -32601);
    }

    #[tokio::test]
    async fn speak_sends_who_and_what_kind_and_reports_the_queue() {
        let fake = Fake {
            answer: Some(
                json!({"status":"queued","id":7,"ahead":2,"behind":"Codex · web",
                "others_waiting":2,"you_were_stopped":true}),
            ),
            ..Fake::default()
        };
        let said = fake.said.clone();
        let replies = talk(
            fake,
            &[
                init(),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
                    "name":"speak","arguments":{"text":"Is it ok to ship?","kind":"question"}}}),
            ],
        )
        .await;
        let result = &replies[1]["result"];
        assert_eq!(result["isError"], false);
        assert_eq!(
            result["content"][0]["text"],
            "Queued behind Codex · web (2 lines ahead). 2 other agents are waiting to speak. \
             The user stopped your last line."
        );
        let body = &said.lock().unwrap()[0];
        assert_eq!(body["agent"], "Claude Code");
        assert_eq!(body["session"], "s1");
        assert_eq!(body["project"], "yap");
        assert_eq!(body["kind"], "question");
        assert_eq!(body["interrupt"], false);
    }

    #[tokio::test]
    async fn failures_come_back_as_tool_errors() {
        let replies = talk(
            Fake::default(),
            &[
                init(),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
                    "name":"speak","arguments":{"text":"hi"}}}),
                json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
                    "name":"speak","arguments":{"text":"hi","kind":"shout"}}}),
            ],
        )
        .await;
        assert_eq!(replies[1]["result"]["isError"], true);
        assert_eq!(
            replies[1]["result"]["content"][0]["text"],
            "Not spoken: No ElevenLabs key yet. Add one in yap settings."
        );
        assert_eq!(replies[2]["result"]["isError"], true);
    }

    #[test]
    fn short_answers() {
        assert_eq!(
            describe(&json!({"status":"queued","ahead":0,"others_waiting":0})),
            "Speaking now."
        );
        assert_eq!(
            describe(&json!({"status":"sound_off"})),
            "Not spoken: the user has turned sound off. Say it in text instead."
        );
        assert_eq!(display_name("codex-mcp-client"), "Codex");
        assert_eq!(display_name("some-new-agent"), "some-new-agent");
    }
}
