//! An MCP front for the first run (docs/first-run.md): an agent in Claude
//! Code, Cursor or any MCP client calls a module as a tool, and sees what the
//! worker served and what it refused.
//!
//! It is a client of the control socket and nothing more. Each tool names one
//! configured module and one actor; a call is one `dispatch` with `wait`, and
//! the answer is the module's own report of what it asked for and what it was
//! given. It can dispatch only the tools its file lists, so an agent cannot
//! reach `remember`, `actor-status` or any other control request through it.
//!
//! The transport is MCP's stdio one: one JSON-RPC message per line on stdin,
//! one per line on stdout. Nothing else is written to stdout; logs go to
//! stderr.

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

/// The protocol revisions this front answers. A client asking for one of
/// them gets it back; any other gets the first.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// The longest message line read from the client.
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

/// The longest a call waits for the runtime to finish starting.
pub const READY_WAIT: Duration = Duration::from_secs(180);

/// One tool: a configured module, the actor it runs as, and what the client
/// is told about it.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolSpec {
    pub name: String,
    pub module: String,
    pub actor: String,
    pub description: String,
    pub input_schema: Value,
    /// A sentence for each refusal the module can report, keyed by what it
    /// got back (`Err(unauthorized)`): the rule, and where it is decided.
    #[serde(default)]
    pub explain: BTreeMap<String, String>,
}

/// The tools file: `{"tools": [...]}`.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolsFile {
    tools: Vec<ToolSpec>,
}

/// Read and check a tools file.
pub fn load_tools(path: &Path) -> Result<Vec<ToolSpec>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let file: ToolsFile =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if file.tools.is_empty() {
        return Err(format!("{} lists no tools", path.display()));
    }
    let mut seen = std::collections::BTreeSet::new();
    for tool in &file.tools {
        if !seen.insert(tool.name.as_str()) {
            return Err(format!("tool {:?} is listed twice", tool.name));
        }
        if !tool.input_schema.is_object() {
            return Err(format!(
                "tool {:?}: input_schema is not an object",
                tool.name
            ));
        }
    }
    Ok(file.tools)
}

fn reply(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error(id: &Value, code: i64, message: impl Into<String>) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message.into()}})
}

fn text_result(text: String, structured: Option<Value>, is_error: bool) -> Value {
    let mut result = json!({"content": [{"type": "text", "text": text}], "isError": is_error});
    if let Some(structured) = structured {
        result["structuredContent"] = structured;
    }
    result
}

/// The module's report in a job's output: an object, or a string holding
/// one.
fn report_of(output: &Value) -> Option<Value> {
    match output {
        Value::Object(_) => Some(output.clone()),
        Value::String(s) => serde_json::from_str::<Value>(s)
            .ok()
            .filter(Value::is_object),
        _ => None,
    }
}

/// What the client is shown for a control socket's answer to a dispatch.
#[must_use]
pub fn describe_answer(tool: &ToolSpec, answer: &Value) -> Value {
    if answer.get("ok").and_then(Value::as_bool) != Some(true) {
        let why = answer
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("the controller gave no reason");
        return text_result(
            format!("The controller did not dispatch {}: {why}", tool.module),
            None,
            true,
        );
    }
    let state = answer
        .pointer("/job/state")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let job_id = answer
        .pointer("/job/job_id")
        .and_then(Value::as_str)
        .unwrap_or("?");
    let worker = answer
        .pointer("/job/outcome/worker_id")
        .and_then(Value::as_str)
        .filter(|w| !w.is_empty())
        .unwrap_or("no worker");
    if state != "completed" {
        let why = answer
            .pointer("/job/outcome/error")
            .and_then(Value::as_str)
            .unwrap_or("no reason was recorded");
        return text_result(
            format!("Job {job_id} ended {state}: {why}"),
            answer.get("job").cloned(),
            true,
        );
    }
    let Some(report) = answer.pointer("/job/outcome/output").and_then(report_of) else {
        return text_result(
            format!("Job {job_id} completed, but its output is not a report this front reads."),
            answer.get("job").cloned(),
            true,
        );
    };
    let field = |k: &str| report.get(k).and_then(Value::as_str).unwrap_or("");
    let outcome = field("outcome");
    let got = field("got");
    let mut lines = vec![format!(
        "{}: {} returned {}",
        outcome.to_uppercase(),
        field("call"),
        got
    )];
    match outcome {
        "refused" => lines.push(match tool.explain.get(got) {
            Some(why) => format!("Why: {why}"),
            None => "Why: the worker refused the call before it was made.".to_string(),
        }),
        _ => {
            let note = field("note");
            if !note.is_empty() {
                lines.push(format!("Note: {note}"));
            }
        }
    }
    lines.push(format!(
        "Module {} ran as actor {} in job {job_id}, on {worker}.",
        tool.module, tool.actor
    ));
    text_result(lines.join("\n"), Some(report), false)
}

/// The answer to one client message, or `None` for a notification.
///
/// `dispatch` sends one control request and returns its answer; the caller
/// decides how (the control socket, or a stand-in in a test).
pub async fn handle_message<F>(message: &Value, tools: &[ToolSpec], dispatch: F) -> Option<Value>
where
    F: AsyncFnOnce(Value) -> Result<Value, String>,
{
    let Some(object) = message.as_object() else {
        return Some(error(&Value::Null, -32600, "a message is one JSON object"));
    };
    let id = object.get("id").cloned();
    let method = object.get("method").and_then(Value::as_str).unwrap_or("");
    let Some(id) = id else {
        // A notification (initialized, cancelled, …): nothing is answered.
        return None;
    };
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| PROTOCOL_VERSIONS.contains(v))
                .unwrap_or(PROTOCOL_VERSIONS[0]);
            reply(
                &id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "argix-runtime", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": "Each tool is a WebAssembly module run by a worker that holds no credentials. \
                        Its answer says what the module asked for and whether the worker served or refused it.",
                }),
            )
        }
        "ping" => reply(&id, json!({})),
        "tools/list" => {
            let listed: Vec<Value> = tools
                .iter()
                .map(|t| {
                    json!({"name": t.name, "description": t.description, "inputSchema": t.input_schema})
                })
                .collect();
            reply(&id, json!({"tools": listed}))
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let Some(tool) = tools.iter().find(|t| t.name == name) else {
                return Some(error(&id, -32602, format!("no tool is named {name:?}")));
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !arguments.is_object() {
                return Some(error(&id, -32602, "arguments is not an object"));
            }
            let request = json!({
                "cmd": "dispatch",
                "module": tool.module,
                "actor": tool.actor,
                "input": arguments,
                "wait": true,
            });
            match dispatch(request).await {
                Ok(answer) => reply(&id, describe_answer(tool, &answer)),
                Err(why) => reply(
                    &id,
                    text_result(
                        format!("The runtime could not be reached: {why}"),
                        None,
                        true,
                    ),
                ),
            }
        }
        "" => error(&id, -32600, "the message names no method"),
        other => error(
            &id,
            -32601,
            format!("{other} is not a method this server has"),
        ),
    })
}

/// Wait until `ready` exists, at most [`READY_WAIT`].
async fn wait_ready(ready: Option<&Path>) -> Result<(), String> {
    let Some(ready) = ready else { return Ok(()) };
    let deadline = tokio::time::Instant::now() + READY_WAIT;
    while !ready.exists() {
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "the runtime did not finish starting in {}s",
                READY_WAIT.as_secs()
            ));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(())
}

/// Serve MCP on stdin and stdout until stdin closes.
pub async fn serve_stdio(
    tools: Vec<ToolSpec>,
    control_dir: PathBuf,
    ready: Option<PathBuf>,
) -> Result<(), String> {
    let mut input = BufReader::new(tokio::io::stdin());
    let mut output = tokio::io::stdout();
    loop {
        let mut line = Vec::new();
        let mut limited = (&mut input).take(MAX_MESSAGE_BYTES as u64 + 1);
        match limited.read_until(b'\n', &mut line).await {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            Err(e) => return Err(format!("stdin: {e}")),
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let answer = if line.len() > MAX_MESSAGE_BYTES {
            Some(error(
                &Value::Null,
                -32600,
                format!("a message is at most {MAX_MESSAGE_BYTES} bytes"),
            ))
        } else {
            match serde_json::from_slice::<Value>(&line) {
                Err(e) => Some(error(&Value::Null, -32700, format!("not JSON: {e}"))),
                Ok(message) => {
                    handle_message(&message, &tools, async |request| {
                        wait_ready(ready.as_deref()).await?;
                        crate::control::call(&control_dir, &request).await
                    })
                    .await
                }
            }
        };
        if let Some(answer) = answer {
            let mut bytes = serde_json::to_vec(&answer).map_err(|e| e.to_string())?;
            bytes.push(b'\n');
            output
                .write_all(&bytes)
                .await
                .map_err(|e| format!("stdout: {e}"))?;
            output.flush().await.map_err(|e| format!("stdout: {e}"))?;
        }
        if line.len() > MAX_MESSAGE_BYTES {
            return Err("the client sent a message over the limit".to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "use_secret".into(),
            module: "use-secret".into(),
            actor: "visitor".into(),
            description: "Sign a message with a stored secret.".into(),
            input_schema: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
            explain: BTreeMap::from([(
                "Err(unauthorized)".to_string(),
                "the grant does not name this path".to_string(),
            )]),
        }]
    }

    async fn never(_: Value) -> Result<Value, String> {
        panic!("nothing should be dispatched")
    }

    #[tokio::test]
    async fn it_answers_initialize_with_a_version_it_speaks() {
        let asked = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "t"}}});
        let answer = handle_message(&asked, &tools(), never)
            .await
            .expect("answered");
        assert_eq!(answer["result"]["protocolVersion"], "2025-03-26");
        assert!(answer["result"]["capabilities"]["tools"].is_object());

        let unknown = json!({"jsonrpc": "2.0", "id": 2, "method": "initialize",
            "params": {"protocolVersion": "1999-01-01"}});
        let answer = handle_message(&unknown, &tools(), never)
            .await
            .expect("answered");
        assert_eq!(answer["result"]["protocolVersion"], PROTOCOL_VERSIONS[0]);
    }

    #[tokio::test]
    async fn a_notification_gets_no_answer_and_an_unknown_method_an_error() {
        let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        assert!(handle_message(&note, &tools(), never).await.is_none());
        let unknown = json!({"jsonrpc": "2.0", "id": 3, "method": "resources/list"});
        let answer = handle_message(&unknown, &tools(), never)
            .await
            .expect("answered");
        assert_eq!(answer["error"]["code"], -32601);
        let not_object = json!([1, 2]);
        let answer = handle_message(&not_object, &tools(), never)
            .await
            .expect("answered");
        assert_eq!(answer["error"]["code"], -32600);
    }

    #[tokio::test]
    async fn the_tool_list_is_the_file_and_nothing_else() {
        let list = json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"});
        let answer = handle_message(&list, &tools(), never)
            .await
            .expect("answered");
        let listed = answer["result"]["tools"].as_array().expect("tools");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["name"], "use_secret");
        assert!(listed[0]["inputSchema"].is_object());

        // A name the file does not list dispatches nothing.
        let call = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": {"name": "remember", "arguments": {}}});
        let answer = handle_message(&call, &tools(), never)
            .await
            .expect("answered");
        assert_eq!(answer["error"]["code"], -32602);
    }

    #[tokio::test]
    async fn a_call_is_one_dispatch_of_the_tools_module_for_its_actor() {
        let call = json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call",
            "params": {"name": "use_secret", "arguments": {"path": "demo/admin_token"}}});
        let report = json!({"outcome": "refused", "call": "secrets::get-secret(\"demo/admin_token\")",
            "got": "Err(unauthorized)"});
        let answer = handle_message(&call, &tools(), async |request: Value| {
            assert_eq!(request["cmd"], "dispatch");
            assert_eq!(request["module"], "use-secret");
            assert_eq!(request["actor"], "visitor");
            assert_eq!(request["wait"], true);
            assert_eq!(request["input"]["path"], "demo/admin_token");
            Ok(
                json!({"ok": true, "ended": true, "job": {"job_id": "j1", "state": "completed",
                "outcome": {"output": report.to_string(), "worker_id": "w1"}}}),
            )
        })
        .await
        .expect("answered");
        let result = &answer["result"];
        assert_eq!(result["isError"], false);
        let text = result["content"][0]["text"].as_str().expect("text");
        assert!(text.starts_with("REFUSED: "), "{text}");
        assert!(
            text.contains("Why: the grant does not name this path"),
            "{text}"
        );
        assert_eq!(result["structuredContent"]["outcome"], "refused");
    }

    #[test]
    fn a_job_that_did_not_complete_is_an_error_result() {
        let tool = &tools()[0];
        let failed = describe_answer(
            tool,
            &json!({"ok": true, "job": {"job_id": "j", "state": "timeout",
                "outcome": {"output": null, "error": "no result", "worker_id": ""}}}),
        );
        assert_eq!(failed["isError"], true);
        let refused = describe_answer(tool, &json!({"ok": false, "error": "no actor"}));
        assert_eq!(refused["isError"], true);
        let served = describe_answer(
            tool,
            &json!({"ok": true, "job": {"job_id": "j", "state": "completed",
                "outcome": {"output": {"outcome": "served", "call": "c", "got": "hmac-sha256:ab",
                    "note": "never entered"}, "worker_id": "w"}}}),
        );
        assert_eq!(served["isError"], false);
        let text = served["content"][0]["text"].as_str().expect("text");
        assert!(
            text.contains("SERVED") && text.contains("Note: never entered"),
            "{text}"
        );
    }

    #[test]
    fn a_tools_file_must_list_named_tools_with_schemas() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("tools.json");
        std::fs::write(&path, r#"{"tools": []}"#).expect("write");
        assert!(load_tools(&path).is_err());
        std::fs::write(
            &path,
            r#"{"tools": [{"name":"a","module":"m","actor":"x","description":"d","input_schema":{}},
                          {"name":"a","module":"m","actor":"x","description":"d","input_schema":{}}]}"#,
        )
        .expect("write");
        assert!(load_tools(&path).expect_err("twice").contains("twice"));
        std::fs::write(
            &path,
            r#"{"tools": [{"name":"a","module":"m","actor":"x","description":"d","input_schema":{},"shell":"x"}]}"#,
        )
        .expect("write");
        assert!(load_tools(&path).is_err(), "an unknown field is refused");
    }
}
