//! **A clean-room step's agent, as its pane shows it** (`AMB-D-1226`) — the stream-json lines Claude
//! Code prints ([`crate::harness::CleanRoom::args`]) put into the lines a person reads in the run's pane:
//! the sentence it is writing as it is written, each tool it calls with what it was handed, how that
//! came out, what it was refused and why, and what the whole cost in time and money.
//!
//! ```text
//! ● Started  claude-opus-5-5 / tools: Edit Glob Grep Read Write / acceptEdits
//! … Thinking (about 259 tokens)
//! ▸ Write  out.txt (2 lines)
//!   │ one
//!   │ two
//!   ✓ created
//! ▸ Read   /etc/hosts
//!   ! denied: --restricted: path outside the working directory
//! The file is written.
//! ■ Done  21.9 s / 7 turns / $0.046 / 1 denied
//! ```
//!
//! **Only what is drawn is put together here.** What the agent printed is kept as it was printed
//! ([`super::automation_clean_room::Waited::output_tail`]), and the end of a turn and the step's report
//! are read off those raw lines, not off these.
//!
//! **What the model thought is not shown**, because it is not printed: a thinking block arrives empty,
//! and all there is to say is that it thought and about how much (`system/thinking_tokens`).
//!
//! A line that is not stream-json — something the program said on its standard error — is drawn as it
//! is. A stream-json line nobody reads here — a rate limit, a status, the start of a message — is
//! drawn as nothing.
//!
//! The words are the reader's language's, picked as the step starts (`auto.say.room.*`,
//! [`crate::run_wording::room`]); a tool's name, a path and a reason Claude Code gave are drawn as they
//! were printed.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::run_wording::room as say;

/// How many lines of what a Write puts in a file are drawn under it before the rest is cut.
const BODY_LINES: usize = 6;

/// How many characters of a one-line summary — an Edit's text, an error, a result — are drawn before
/// the rest is cut.
const SNIPPET: usize = 160;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const CYAN: &str = "\x1b[36m";

/// **What has been read of the agent's lines so far** — what is needed to draw the next one: a line is
/// cut across chunks, a tool's arguments across many lines, and a tool's result names it only by id.
pub struct View {
    language: String,
    /// The line being read, until its line feed.
    line: Vec<u8>,
    /// The folder the agent works in (`system/init`), which a path under it is drawn relative to.
    cwd: Option<String>,
    /// The content blocks of the message being streamed, by their index in it.
    blocks: HashMap<u64, Block>,
    /// Each tool call drawn, by its id, for its result and its refusal to be drawn under.
    tools: HashMap<String, Tool>,
    /// The ids of the tool calls that were refused: their refusal is drawn, and the error result that
    /// follows it is not drawn again.
    denied: HashSet<String>,
    /// Whether the agent's messages are streamed (`--include-partial-messages`): its text has been
    /// drawn as it was written, and the whole message that follows is not drawn again.
    streamed: bool,
    /// Whether what is drawn so far ends a line — false while a sentence is being written.
    at_line_start: bool,
}

/// A content block of the message being streamed.
enum Block {
    Text,
    /// A tool call, its arguments' JSON as far as it has arrived.
    Tool { id: String, name: String, json: String },
    Other,
}

/// A tool call drawn.
struct Tool {
    name: String,
}

impl View {
    /// A view that words what it draws in `language`.
    pub fn new(language: &str) -> View {
        View {
            language: language.to_string(),
            line: Vec::new(),
            cwd: None,
            blocks: HashMap::new(),
            tools: HashMap::new(),
            denied: HashSet::new(),
            streamed: false,
            at_line_start: true,
        }
    }

    /// **Read a chunk of what the agent printed, and answer what to draw for it** — for each line it
    /// finished, that line as the pane draws it, each line of that ended in a carriage return and a
    /// line feed. What follows the chunk's last line feed waits for the next.
    pub fn read(&mut self, chunk: &[u8]) -> Vec<u8> {
        let mut out = String::new();
        for &b in chunk {
            if b == b'\n' {
                let line = std::mem::take(&mut self.line);
                self.draw(&line, &mut out);
            } else {
                self.line.push(b);
            }
        }
        out.into_bytes()
    }

    /// **The agent has ended**: what it printed after its last line feed is drawn, and a sentence it
    /// left open is ended.
    pub fn finish(&mut self) -> Vec<u8> {
        let mut out = String::new();
        if !self.line.is_empty() {
            let line = std::mem::take(&mut self.line);
            self.draw(&line, &mut out);
        }
        self.end_text(&mut out);
        out.into_bytes()
    }

    fn word(&self, key: &str, slots: &[(&str, &str)]) -> String {
        say(&self.language, key, slots)
    }

    /// Draw one line the agent printed, without its line feed.
    fn draw(&mut self, line: &[u8], out: &mut String) {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let value = match serde_json::from_slice::<Value>(line) {
            Ok(value) if value.is_object() => value,
            _ => {
                self.end_text(out);
                out.push_str(&String::from_utf8_lossy(line));
                out.push_str("\r\n");
                return;
            }
        };
        match value.get("type").and_then(Value::as_str) {
            Some("system") => self.system(&value, out),
            Some("stream_event") => self.stream_event(&value["event"], out),
            Some("assistant") => self.assistant(&value, out),
            Some("user") => self.user(&value, out),
            Some("result") => self.result(&value, out),
            _ => {}
        }
    }

    fn system(&mut self, value: &Value, out: &mut String) {
        match value.get("subtype").and_then(Value::as_str) {
            Some("init") => {
                self.cwd = value.get("cwd").and_then(Value::as_str).map(str::to_string);
                let mut parts = Vec::new();
                if let Some(model) = value.get("model").and_then(Value::as_str) {
                    parts.push(model.to_string());
                }
                if let Some(tools) = value.get("tools").and_then(Value::as_array) {
                    let mut names: Vec<&str> = tools.iter().filter_map(Value::as_str).collect();
                    names.sort_unstable();
                    parts.push(self.word("tools", &[("tools", &names.join(" "))]));
                }
                if let Some(mode) = value.get("permissionMode").and_then(Value::as_str) {
                    parts.push(mode.to_string());
                }
                let head = format!("{BOLD}● {}{RESET}", self.word("started", &[]));
                self.put_line(out, &join_after(&head, &parts));
            }
            Some("thinking_tokens") => {
                let n = value.get("estimated_tokens").and_then(Value::as_u64).unwrap_or(0).to_string();
                let said = self.word("thinking", &[("n", &n)]);
                self.put_line(out, &format!("{DIM}… {said}{RESET}"));
            }
            Some("permission_denied") => {
                let id = value.get("tool_use_id").and_then(Value::as_str).unwrap_or_default().to_string();
                if !self.tools.contains_key(&id) {
                    let name = value.get("tool_name").and_then(Value::as_str).unwrap_or_default();
                    self.put_tool(out, &id, name, &Value::Null);
                }
                let why = ["decision_reason", "message"]
                    .iter()
                    .find_map(|key| value.get(*key).and_then(Value::as_str).filter(|s| !s.trim().is_empty()))
                    .unwrap_or_default();
                let said = self.word("denied", &[("why", &snippet(why))]);
                // A plain `!`: an emoji mark (⛔) is one cell to xterm but drawn two wide, in its own colors.
                self.put_line(out, &format!("  {YELLOW}!{RESET} {said}"));
                self.denied.insert(id);
            }
            _ => {}
        }
    }

    fn stream_event(&mut self, event: &Value, out: &mut String) {
        self.streamed = true;
        let index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
        match event.get("type").and_then(Value::as_str) {
            Some("content_block_start") => {
                let started = &event["content_block"];
                let block = match started.get("type").and_then(Value::as_str) {
                    Some("text") => Block::Text,
                    Some("tool_use") => Block::Tool {
                        id: started.get("id").and_then(Value::as_str).unwrap_or_default().to_string(),
                        name: started.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
                        json: String::new(),
                    },
                    _ => Block::Other,
                };
                self.blocks.insert(index, block);
            }
            Some("content_block_delta") => {
                let delta = &event["delta"];
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        let text = delta.get("text").and_then(Value::as_str).unwrap_or_default().to_string();
                        self.put_text(out, &text);
                    }
                    Some("input_json_delta") => {
                        let part = delta.get("partial_json").and_then(Value::as_str).unwrap_or_default();
                        if let Some(Block::Tool { json, .. }) = self.blocks.get_mut(&index) {
                            json.push_str(part);
                        }
                    }
                    _ => {}
                }
            }
            Some("content_block_stop") => match self.blocks.remove(&index) {
                Some(Block::Text) => self.end_text(out),
                Some(Block::Tool { id, name, json }) => {
                    let input = match json.trim() {
                        "" => Value::Object(serde_json::Map::new()),
                        json => serde_json::from_str(json).unwrap_or(Value::Null),
                    };
                    self.put_tool(out, &id, &name, &input);
                }
                Some(Block::Other) | None => {}
            },
            _ => {}
        }
    }

    /// A whole message of the agent's: what was not streamed already is drawn from it.
    fn assistant(&mut self, value: &Value, out: &mut String) {
        let Some(content) = value["message"].get("content").and_then(Value::as_array) else { return };
        for item in content {
            match item.get("type").and_then(Value::as_str) {
                Some("text") if !self.streamed => {
                    let text = item.get("text").and_then(Value::as_str).unwrap_or_default().to_string();
                    self.put_text(out, &text);
                    self.end_text(out);
                }
                Some("tool_use") => {
                    let id = item.get("id").and_then(Value::as_str).unwrap_or_default();
                    if !self.tools.contains_key(id) {
                        let name = item.get("name").and_then(Value::as_str).unwrap_or_default();
                        self.put_tool(out, id, name, &item["input"]);
                    }
                }
                _ => {}
            }
        }
    }

    /// A message handed back to the agent: each tool result in it is drawn under its call.
    fn user(&mut self, value: &Value, out: &mut String) {
        let Some(content) = value["message"].get("content").and_then(Value::as_array) else { return };
        let extra = &value["tool_use_result"];
        for item in content.iter().filter(|item| item.get("type").and_then(Value::as_str) == Some("tool_result")) {
            let id = item.get("tool_use_id").and_then(Value::as_str).unwrap_or_default();
            if self.denied.contains(id) {
                continue;
            }
            let text = result_text(&item["content"]);
            if item.get("is_error").and_then(Value::as_bool) == Some(true) {
                let said = self.word("failed", &[("why", &snippet(first_line(&text)))]);
                self.put_line(out, &format!("  {RED}✗{RESET} {said}"));
                continue;
            }
            let name = self.tools.get(id).map(|tool| tool.name.as_str()).unwrap_or_default();
            let said = match name {
                "Read" => {
                    let n = extra["file"].get("numLines").and_then(Value::as_u64).unwrap_or_else(|| text.lines().count() as u64);
                    self.word("lines", &[("n", &n.to_string())])
                }
                "Write" if extra.get("type").and_then(Value::as_str) == Some("create") => self.word("created", &[]),
                "Write" | "Edit" => self.word("updated", &[]),
                _ => snippet(first_line(&text)),
            };
            self.put_line(out, format!("  {GREEN}✓{RESET} {said}").trim_end());
        }
    }

    /// The end of a turn: how it ended, how long it took, how many turns, what it cost and how much
    /// of it was refused.
    fn result(&mut self, value: &Value, out: &mut String) {
        let ok = value.get("subtype").and_then(Value::as_str) == Some("success")
            && value.get("is_error").and_then(Value::as_bool) != Some(true);
        let interrupted = value.get("terminal_reason").and_then(Value::as_str) == Some("aborted_streaming");
        let ended = match (ok, interrupted) {
            (true, _) => self.word("done", &[]),
            (false, true) => self.word("interrupted", &[]),
            (false, false) => self.word("error", &[]),
        };
        let mut parts = Vec::new();
        if let Some(ms) = value.get("duration_ms").and_then(Value::as_f64) {
            parts.push(self.word("seconds", &[("n", &format!("{:.1}", ms / 1000.0))]));
        }
        if let Some(turns) = value.get("num_turns").and_then(Value::as_u64) {
            parts.push(self.word("turns", &[("n", &turns.to_string())]));
        }
        if let Some(cost) = value.get("total_cost_usd").and_then(Value::as_f64) {
            parts.push(format!("${cost:.3}"));
        }
        if let Some(denials) = value.get("permission_denials").and_then(Value::as_array) {
            parts.push(self.word("denials", &[("n", &denials.len().to_string())]));
        }
        let head = format!("{BOLD}■ {ended}{RESET}");
        self.put_line(out, &join_after(&head, &parts));
    }

    /// Draw a tool call — its name, what it works on, and for a Write or an Edit what it writes — and
    /// keep it for its result.
    fn put_tool(&mut self, out: &mut String, id: &str, name: &str, input: &Value) {
        self.tools.insert(id.to_string(), Tool { name: name.to_string() });
        let path = input.get("file_path").and_then(Value::as_str).map(|p| self.relative(p));
        let mut body = Vec::new();
        let summary = match name {
            "Read" => path.unwrap_or_default(),
            "Write" => {
                let content = input.get("content").and_then(Value::as_str).unwrap_or_default();
                let lines: Vec<&str> = content.lines().collect();
                body.extend(lines.iter().take(BODY_LINES).map(|l| snippet(l)));
                if lines.len() > BODY_LINES {
                    body.push("…".to_string());
                }
                let n = lines.len().to_string();
                self.word("writeLines", &[("path", &path.unwrap_or_default()), ("n", &n)])
            }
            "Edit" => {
                for (mark, key) in [("-", "old_string"), ("+", "new_string")] {
                    let text = input.get(key).and_then(Value::as_str).unwrap_or_default();
                    body.push(format!("{mark} {}", snippet(&text.lines().collect::<Vec<_>>().join(" / "))));
                }
                path.unwrap_or_default()
            }
            "Glob" | "Grep" => {
                let pattern = input.get("pattern").and_then(Value::as_str).unwrap_or_default();
                match input.get("path").and_then(Value::as_str) {
                    Some(under) => format!("{pattern}  {}", self.relative(under)),
                    None => pattern.to_string(),
                }
            }
            _ if input.is_null() => String::new(),
            _ => snippet(&input.to_string()),
        };
        self.put_line(out, format!("{CYAN}▸ {BOLD}{name:<6}{RESET} {summary}").trim_end());
        for line in body {
            self.put_line(out, &format!("  {DIM}│ {line}{RESET}"));
        }
    }

    /// `path`, relative to the folder the agent works in where it is under it.
    fn relative(&self, path: &str) -> String {
        let Some(cwd) = self.cwd.as_deref() else { return path.to_string() };
        let cwd = cwd.trim_end_matches('/');
        match path.strip_prefix(cwd).map(|rest| (rest, rest.strip_prefix('/'))) {
            Some(("", _)) => ".".to_string(),
            Some((_, Some(under))) => under.to_string(),
            _ => path.to_string(),
        }
    }

    /// Draw part of a sentence the agent is writing, as it arrives.
    fn put_text(&mut self, out: &mut String, text: &str) {
        if text.is_empty() {
            return;
        }
        out.push_str(&text.replace("\r\n", "\n").replace('\n', "\r\n"));
        self.at_line_start = text.ends_with('\n');
    }

    /// End a sentence being written, where one is.
    fn end_text(&mut self, out: &mut String) {
        if !self.at_line_start {
            out.push_str("\r\n");
            self.at_line_start = true;
        }
    }

    /// Draw `line` on a line of its own.
    fn put_line(&mut self, out: &mut String, line: &str) {
        self.end_text(out);
        out.push_str(line);
        out.push_str("\r\n");
    }
}

/// `head`, two spaces, and `parts` joined by slashes — or `head` alone where there are none.
fn join_after(head: &str, parts: &[String]) -> String {
    match parts.is_empty() {
        true => head.to_string(),
        false => format!("{head}  {}", parts.join(" / ")),
    }
}

/// The text of a tool result: a string as it is, or the text items of a list joined, with the marks
/// Claude Code wraps an error in taken off.
fn result_text(content: &Value) -> String {
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(items) => {
            items.iter().filter_map(|item| item.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n")
        }
        _ => String::new(),
    };
    text.replace("<tool_use_error>", "").replace("</tool_use_error>", "")
}

/// The first line of `text` with anything in it, trimmed.
fn first_line(text: &str) -> &str {
    text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default()
}

/// `text` without its control characters, cut at [`SNIPPET`] characters.
fn snippet(text: &str) -> String {
    let clean: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    match clean.char_indices().nth(SNIPPET) {
        Some((at, _)) => format!("{}…", &clean[..at]),
        None => clean,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `view` draws for `lines`, each given its line feed, with the colours taken off and each
    /// carriage return and line feed read as a line break.
    fn drawn(view: &mut View, lines: &[&str]) -> String {
        let mut bytes = Vec::new();
        for line in lines {
            bytes.extend(view.read(format!("{line}\n").as_bytes()));
        }
        bytes.extend(view.finish());
        plain(&bytes)
    }

    /// `bytes` as text, without the escape sequences that colour it, and with `\r\n` read as `\n`.
    fn plain(bytes: &[u8]) -> String {
        let text = String::from_utf8(bytes.to_vec()).expect("utf-8");
        assert!(!text.replace("\r\n", "").contains('\n'), "every line feed after a carriage return: {text:?}");
        let mut out = String::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
                continue;
            }
            out.push(c);
        }
        out.replace("\r\n", "\n")
    }

    /// **The sample the investigation made of a run** (`AMB-T-17904`), line by line: the start, the
    /// thinking, each tool with what it was handed and how it came out, a refusal and its reason, the
    /// sentence as it was streamed, and the end — paths under the working folder drawn relative to it,
    /// and the whole messages that repeat what was streamed not drawn again.
    #[test]
    fn a_run_is_drawn_as_the_sample_shows_it() {
        let mut view = View::new("ja");
        let lines = [
            r#"{"type":"system","subtype":"init","cwd":"/r/room","model":"claude-opus-5-5","tools":["Write","Read","Edit","Glob","Grep"],"permissionMode":"acceptEdits"}"#,
            r#"{"type":"system","subtype":"status","status":"requesting"}"#,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":""}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#,
            r#"{"type":"system","subtype":"thinking_tokens","estimated_tokens":259}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1","name":"Read","input":{}}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":"}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"/r/room/input.txt\"}"}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_stop","index":1}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/r/room/input.txt"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"1\tりんご\n2\tみかん\n3\tおわり"}]},"tool_use_result":{"type":"text","file":{"numLines":3}}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Write","input":{"file_path":"/r/room/out.txt","content":"みかん\nりんご\n"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":"File created"}]},"tool_use_result":{"type":"create"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t3","name":"Edit","input":{"file_path":"/r/room/out.txt","old_string":"みかん\nりんご","new_string":"みかん\nりんご\nおわり"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t3","content":"updated"}]},"tool_use_result":{"structuredPatch":[]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t4","name":"Read","input":{"file_path":"/etc/hosts"}}]}}"#,
            r#"{"type":"system","subtype":"permission_denied","tool_name":"Read","tool_use_id":"t4","decision_reason":"--restricted: path outside the working directory","message":"denied"}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t4","content":"denied","is_error":true}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t5","name":"Read","input":{"file_path":"/r/room/missing.txt"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t5","content":"<tool_use_error>File does not exist. Note: …</tool_use_error>","is_error":true}]}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"成功：1) input.txt"}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":" の読み込み\n2) 書き出し"}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"成功：1) input.txt の読み込み\n2) 書き出し"}]}}"#,
            r#"{"type":"rate_limit_event","rate_limit_info":{}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":21900,"num_turns":7,"total_cost_usd":0.0461,"permission_denials":[{},{}],"result":"成功"}"#,
        ];

        assert_eq!(
            drawn(&mut view, &lines),
            "● 開始  claude-opus-5-5 / ツール: Edit Glob Grep Read Write / acceptEdits\n\
             … 考えています（約 259 トークン）\n\
             ▸ Read   input.txt\n\
             \x20 ✓ 3 行\n\
             ▸ Write  out.txt（2 行）\n\
             \x20 │ みかん\n\
             \x20 │ りんご\n\
             \x20 ✓ 作成\n\
             ▸ Edit   out.txt\n\
             \x20 │ - みかん / りんご\n\
             \x20 │ + みかん / りんご / おわり\n\
             \x20 ✓ 更新\n\
             ▸ Read   /etc/hosts\n\
             \x20 ! 断られた：--restricted: path outside the working directory\n\
             ▸ Read   missing.txt\n\
             \x20 ✗ 失敗：File does not exist. Note: …\n\
             成功：1) input.txt の読み込み\n\
             2) 書き出し\n\
             ■ 完了  21.9 秒 / 7 ターン / $0.046 / 断られた操作 2 件\n"
        );
    }

    /// **A line is drawn once it is whole**, however the pipe cut it, and the words follow the
    /// language the view was made in.
    #[test]
    fn a_line_cut_across_chunks_is_drawn_once_it_is_whole() {
        let mut view = View::new("en");
        let line = r#"{"type":"system","subtype":"thinking_tokens","estimated_tokens":12}"#;
        let (a, b) = line.split_at(20);
        assert!(view.read(a.as_bytes()).is_empty());
        assert_eq!(plain(&view.read(format!("{b}\n").as_bytes())), "… Thinking (about 12 tokens)\n");
    }

    /// **An interrupted turn says so** (`interrupt`, `terminal_reason: aborted_streaming`), and a
    /// sentence it cut off is ended first; any other failed turn says it failed.
    #[test]
    fn an_interrupted_turn_is_drawn_as_interrupted() {
        let mut view = View::new("en");
        let lines = [
            r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Once upon"}}}"#,
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"r"}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_streaming","duration_ms":1500,"num_turns":1}"#,
            r#"{"type":"result","subtype":"error_max_turns","is_error":true}"#,
        ];
        assert_eq!(drawn(&mut view, &lines), "Once upon\n■ Interrupted  1.5 s / 1 turns\n■ Failed\n");
    }

    /// **What is not stream-json is drawn as it was printed** — what the program said on its standard
    /// error — and a whole message is drawn where nothing was streamed.
    #[test]
    fn what_is_not_stream_json_is_drawn_as_it_is_and_an_unstreamed_message_whole() {
        let mut view = View::new("en");
        let lines = [
            "Error: something on stderr",
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"All done."}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"g","name":"Glob","input":{"pattern":"**/*.md"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"g","content":"a.md\nb.md"}]}}"#,
        ];
        assert_eq!(
            drawn(&mut view, &lines),
            "Error: something on stderr\nAll done.\n▸ Glob   **/*.md\n  ✓ a.md\n"
        );
    }

    /// **A long Write is cut** to its first lines, and a long line to its first characters.
    #[test]
    fn a_long_write_is_cut_to_its_first_lines() {
        let mut view = View::new("en");
        let content: Vec<String> = (1..=10).map(|n| format!("line {n}")).collect();
        let input = serde_json::json!({"file_path": "notes.txt", "content": content.join("\n")});
        let line = serde_json::json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "w", "name": "Write", "input": input}
        ]}});
        let shown = drawn(&mut view, &[&line.to_string()]);
        let expected: Vec<String> = std::iter::once("▸ Write  notes.txt (10 lines)".to_string())
            .chain((1..=BODY_LINES).map(|n| format!("  │ line {n}")))
            .chain(std::iter::once("  │ …".to_string()))
            .collect();
        assert_eq!(shown, format!("{}\n", expected.join("\n")));
        assert_eq!(snippet(&"あ".repeat(SNIPPET + 5)), format!("{}…", "あ".repeat(SNIPPET)));
    }
}
