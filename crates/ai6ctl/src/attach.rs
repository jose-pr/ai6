//! `ai6ctl charge attach` and `ai6ctl mission attach`: a line-based client of the gateway's
//! `GET /v1/socket/attach` WebSocket. Each frame the Run shows is printed as one line; each line
//! read from the input is a prompt, or a `/` command. The access token travels in the first
//! WebSocket frame only, never in the URL, and is printed nowhere.

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use ai6::wire::attach::{AttachmentInput, AttachmentMission};
use futures_util::{SinkExt, StreamExt};
use reqwest::Url;
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{WebSocketStream, client_async};

/// How long each step of attaching may take.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Waits {
    /// Connecting, TLS and the WebSocket handshake, each; `None` for no limit.
    pub(crate) connect: Option<Duration>,
    /// The gateway's answer to the hello; `None` for no limit.
    pub(crate) hello: Option<Duration>,
    /// The closing handshake once the person has left; zero does not wait for it.
    pub(crate) leave: Duration,
    /// The Station's answer to prompts made just before leaving; `None` for no limit. A prompt it
    /// has not answered by then is an error, never silence.
    pub(crate) answer: Option<Duration>,
}

/// Runs `future` for at most `limit`; `Err` when it ran out.
async fn within<F: std::future::Future>(
    limit: Option<Duration>,
    future: F,
) -> Result<F::Output, ()> {
    match limit {
        Some(limit) => tokio::time::timeout(limit, future).await.map_err(|_| ()),
        None => Ok(future.await),
    }
}

const USAGE: &str = "type text to prompt the Run; //text prompts with a leading slash; /answer N OPTION, \
/allow N, /refuse N, /interrupt, /detach (or end of input) to leave";

/// What to attach to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    /// A charge's standing Run: `m`, `operation:CODENAME` or `station:ID`.
    Charge(String),
    /// A Mission's live Run.
    Mission { operation: String, mission: String },
}

impl Target {
    pub(crate) fn hello(&self, token: &str, after: Option<u64>) -> AttachmentInput {
        let (charge, mission) = match self {
            Self::Charge(scope) => (Some(scope.clone()), None),
            Self::Mission { operation, mission } => (
                None,
                Some(AttachmentMission {
                    operation: operation.clone(),
                    mission: mission.clone(),
                }),
            ),
        };
        AttachmentInput::Hello {
            token: token.to_owned(),
            charge,
            mission,
            after,
        }
    }
}

/// Attaches through the gateway at `server` (an `http` or `https` origin) with `hello` (see
/// [`Target::hello`]), reading
/// the person's lines from `input` and printing what the Run shows to `out`; the gateway's
/// refusals of a request go to `err`. `authorities` are DER certificates trusted besides the
/// public roots for `https`.
///
/// Returns when the person detaches or the Run closes; an error when the gateway refuses the
/// attachment or the connection ends without either.
pub(crate) async fn attach<I, O, E>(
    server: &Url,
    authorities: &[Vec<u8>],
    hello: AttachmentInput,
    waits: Waits,
    input: I,
    out: &mut O,
    err: &mut E,
) -> Result<(), String>
where
    I: AsyncBufRead + Unpin,
    O: Write,
    E: Write,
{
    let secure = server.scheme() == "https";
    let host = server
        .host_str()
        .map(|host| host.trim_matches(['[', ']']).to_owned())
        .ok_or_else(|| "Universal Exports URL has no host".to_owned())?;
    let port = server
        .port_or_known_default()
        .ok_or_else(|| "Universal Exports URL has no port".to_owned())?;
    let address = format!(
        "{}://{}/v1/socket/attach",
        if secure { "wss" } else { "ws" },
        server.authority()
    );
    let unreachable = || "could not contact Universal Exports".to_owned();

    let tcp = within(waits.connect, TcpStream::connect((host.as_str(), port)))
        .await
        .map_err(|_| unreachable())?
        .map_err(|_| unreachable())?;
    if secure {
        let name = tokio_rustls::rustls::pki_types::ServerName::try_from(host)
            .map_err(|_| "Universal Exports URL has an invalid host name".to_owned())?;
        let connector = tokio_rustls::TlsConnector::from(tls_config(authorities)?);
        let stream = within(waits.connect, connector.connect(name, tcp))
            .await
            .map_err(|_| unreachable())?
            .map_err(|_| "could not establish a TLS connection to Universal Exports".to_owned())?;
        let (socket, _) = within(waits.connect, client_async(address.as_str(), stream))
            .await
            .map_err(|_| unreachable())?
            .map_err(|_| unreachable())?;
        attachment(socket, hello, waits, input, out, err).await
    } else {
        let (socket, _) = within(waits.connect, client_async(address.as_str(), tcp))
            .await
            .map_err(|_| unreachable())?
            .map_err(|_| unreachable())?;
        attachment(socket, hello, waits, input, out, err).await
    }
}

fn tls_config(authorities: &[Vec<u8>]) -> Result<Arc<tokio_rustls::rustls::ClientConfig>, String> {
    use tokio_rustls::rustls::pki_types::CertificateDer;
    use tokio_rustls::rustls::{ClientConfig, RootCertStore, crypto};

    let mut roots = RootCertStore::empty();
    for certificate in webpki_root_certs::TLS_SERVER_ROOT_CERTS {
        roots
            .add(certificate.clone())
            .map_err(|_| "a public root certificate is not usable".to_owned())?;
    }
    for der in authorities {
        roots
            .add(CertificateDer::from(der.clone()))
            .map_err(|_| "a certificate of the CA file is not usable".to_owned())?;
    }
    let config = ClientConfig::builder_with_provider(Arc::new(crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| "could not initialize TLS".to_owned())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// The conversation over an open WebSocket: the hello, then frames out and lines in.
pub(crate) async fn attachment<S, I, O, E>(
    mut socket: WebSocketStream<S>,
    hello: AttachmentInput,
    waits: Waits,
    input: I,
    out: &mut O,
    err: &mut E,
) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin,
    I: AsyncBufRead + Unpin,
    O: Write,
    E: Write,
{
    send(&mut socket, &hello).await?;
    let first = within(waits.hello, next(&mut socket))
        .await
        .map_err(|_| "the gateway did not answer".to_owned())??;
    match first {
        None => return Err("the connection ended before the gateway answered".to_owned()),
        Some(reply) => match reply["type"].as_str() {
            Some("attached") => emit(
                out,
                &format!("attached as {}", text(&reply["client"]).unwrap_or_default()),
            )?,
            Some("error") => return Err(format!("refused: {}", problem(&reply))),
            _ => return Err("the gateway sent something other than an answer".to_owned()),
        },
    }

    let mut lines = input.lines();
    // The prompts sent, numbered as the gateway numbers them, and those not answered yet.
    let mut prompts = Prompts::default();
    loop {
        tokio::select! {
            message = next(&mut socket) => {
                let Some(message) = message? else {
                    return Err("the connection ended".to_owned());
                };
                if prompts.heard(&message, out, err)? {
                    continue;
                }
                match message["type"].as_str() {
                    Some("frame") => {
                        emit(out, &frame_line(&message["frame"]))?;
                        if message["frame"]["kind"] == "closed" {
                            leave(&mut socket, false, waits.leave).await;
                            return Ok(());
                        }
                    }
                    Some("error") => {
                        writeln!(err, "gateway: {}", problem(&message))
                            .and_then(|()| err.flush())
                            .map_err(|_| "could not write output".to_owned())?;
                    }
                    _ => {}
                }
            }
            line = lines.next_line() => {
                let line = line.map_err(|_| "could not read input".to_owned())?;
                let Some(line) = line else {
                    return finish(socket, waits, prompts, out, err).await;
                };
                match parse_line(&line) {
                    Input::Blank => {}
                    Input::Send(request) => {
                        if matches!(request, AttachmentInput::Prompt { .. }) {
                            prompts.sent();
                        }
                        send(&mut socket, &request).await?;
                    }
                    Input::Detach => {
                        return finish(socket, waits, prompts, out, err).await;
                    }
                    Input::Bad(why) => {
                        writeln!(err, "ai6ctl: {why}")
                            .and_then(|()| err.flush())
                            .map_err(|_| "could not write output".to_owned())?;
                    }
                }
            }
        }
    }
}

/// The prompts of an attachment: their number as the gateway counts them, and which the Station
/// has not answered.
#[derive(Default)]
struct Prompts {
    sent: u64,
    waiting: std::collections::BTreeSet<u64>,
    refused: usize,
}

impl Prompts {
    fn sent(&mut self) {
        self.sent += 1;
        self.waiting.insert(self.sent);
    }

    /// Handles the gateway's answer to a prompt, if `message` is one: `accepted` prints
    /// `delivered`, an `error` naming a prompt is told and counted. `true` when it was one.
    fn heard<O: Write, E: Write>(
        &mut self,
        message: &Value,
        out: &mut O,
        err: &mut E,
    ) -> Result<bool, String> {
        let id = message["id"].as_u64();
        match (message["type"].as_str(), id) {
            (Some("accepted"), Some(id)) => {
                self.waiting.remove(&id);
                emit(out, &format!("delivered prompt {id}"))?;
                Ok(true)
            }
            (Some("error"), Some(id)) => {
                self.waiting.remove(&id);
                self.refused += 1;
                writeln!(
                    err,
                    "ai6ctl: prompt {id} was not delivered: {}",
                    problem(message)
                )
                .and_then(|()| err.flush())
                .map_err(|_| "could not write output".to_owned())?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn failure(&self) -> Option<String> {
        (self.refused > 0 || !self.waiting.is_empty()).then(|| {
            format!(
                "{} prompt(s) were not delivered",
                self.refused + self.waiting.len()
            )
        })
    }
}

/// Leaves after the person's last word: tells the gateway, then waits for the Station's answer to
/// the prompts still unanswered, so a prompt followed at once by a detach is not lost. An error
/// when any prompt was refused or never answered.
async fn finish<S, O, E>(
    mut socket: WebSocketStream<S>,
    waits: Waits,
    mut prompts: Prompts,
    out: &mut O,
    err: &mut E,
) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin,
    O: Write,
    E: Write,
{
    let _ = send(&mut socket, &AttachmentInput::Detach {}).await;
    if !prompts.waiting.is_empty() {
        let drain = async {
            while !prompts.waiting.is_empty() {
                match next(&mut socket).await {
                    Ok(Some(message)) => {
                        if !prompts.heard(&message, out, err)? && message["type"] == "error" {
                            writeln!(err, "gateway: {}", problem(&message))
                                .and_then(|()| err.flush())
                                .map_err(|_| "could not write output".to_owned())?;
                        }
                    }
                    _ => break,
                }
            }
            Ok::<(), String>(())
        };
        // Out of time is not an error here: what is still unanswered is counted below.
        if let Ok(done) = within(waits.answer, drain).await {
            done?;
        }
    }
    let _ = tokio::time::timeout(waits.leave, socket.close(None)).await;
    prompts.failure().map_or(Ok(()), Err)
}

/// Leaves the Run, which goes on; `say` tells the gateway first.
async fn leave<S>(socket: &mut WebSocketStream<S>, say: bool, wait: Duration)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if say {
        let _ = send(socket, &AttachmentInput::Detach {}).await;
    }
    let _ = tokio::time::timeout(wait, socket.close(None)).await;
}

async fn send<S>(socket: &mut WebSocketStream<S>, value: &AttachmentInput) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let frame = serde_json::to_string(value)
        .map_err(|_| "could not write the attachment request".to_owned())?;
    socket
        .send(Message::Text(frame.into()))
        .await
        .map_err(|_| "the connection ended".to_owned())
}

/// The next JSON text frame; `None` when the socket closed.
async fn next<S>(socket: &mut WebSocketStream<S>) -> Result<Option<Value>, String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    loop {
        match socket.next().await {
            None | Some(Ok(Message::Close(_))) => return Ok(None),
            Some(Ok(Message::Text(body))) => {
                return serde_json::from_str(body.as_str())
                    .map(Some)
                    .map_err(|_| "the gateway sent a frame that is not JSON".to_owned());
            }
            Some(Ok(_)) => {}
            Some(Err(_)) => return Err("the connection failed".to_owned()),
        }
    }
}

fn emit<O: Write>(out: &mut O, line: &str) -> Result<(), String> {
    writeln!(out, "{line}")
        .and_then(|()| out.flush())
        .map_err(|_| "could not write output".to_owned())
}

/// What a typed line asks.
#[derive(Debug, PartialEq)]
enum Input {
    Blank,
    Send(AttachmentInput),
    Detach,
    Bad(String),
}

fn parse_line(line: &str) -> Input {
    let line = line.trim();
    if line.is_empty() {
        return Input::Blank;
    }
    if let Some(escaped) = line.strip_prefix("//") {
        return Input::Send(AttachmentInput::Prompt {
            text: format!("/{escaped}"),
        });
    }
    let Some(command) = line.strip_prefix('/') else {
        return Input::Send(AttachmentInput::Prompt {
            text: line.to_owned(),
        });
    };
    let words: Vec<&str> = command.split_whitespace().collect();
    let request = |text: &str| {
        text.parse::<u64>()
            .map_err(|_| format!("{text:?} is not a request number; {USAGE}"))
    };
    let answer = |request: Result<u64, String>, option: &str| {
        request.map(|request| {
            Input::Send(AttachmentInput::Answer {
                request,
                option: option.to_owned(),
            })
        })
    };
    let parsed = match words.as_slice() {
        ["answer", number, option] => answer(request(number), option),
        ["allow", number] => answer(request(number), "allow"),
        ["refuse", number] => answer(request(number), "refuse"),
        ["interrupt"] => Ok(Input::Send(AttachmentInput::Interrupt {})),
        ["detach"] => Ok(Input::Detach),
        _ => Err(USAGE.to_owned()),
    };
    parsed.unwrap_or_else(Input::Bad)
}

/// One printable line for a frame of the Run's history.
fn frame_line(frame: &Value) -> String {
    let seq = frame["seq"]
        .as_u64()
        .filter(|seq| *seq > 0)
        .map_or_else(|| "-".to_owned(), |seq| seq.to_string());
    let data = &frame["data"];
    let kind = frame["kind"].as_str().unwrap_or("?");
    let said = |key: &str| text(&data[key]).unwrap_or_default();
    let body = match kind {
        "event" => {
            let what = data["kind"].as_str().unwrap_or("event");
            let mut body = format!("{what}: {}", said("text"));
            if let Some(tools) = data["tools"].as_array().filter(|tools| !tools.is_empty()) {
                let names: Vec<String> = tools.iter().filter_map(text).collect();
                body.push_str(&format!(" [tools: {}]", names.join(", ")));
            }
            body
        }
        "prompt" => format!("prompt from {}: {}", said("from"), said("text")),
        "turn" => match data["state"].as_str() {
            Some("begun") => format!("turn begun by {}", said("by")),
            Some("ended") => format!("turn ended by {}", said("by")),
            _ => format!("turn: {data}"),
        },
        "permission" => {
            let options: Vec<String> = data["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|option| {
                    let id = text(&option["id"]).unwrap_or_default();
                    match text(&option["label"]) {
                        Some(label) if label != id => format!("{id} ({label})"),
                        _ => id,
                    }
                })
                .collect();
            let mut body = format!(
                "permission {}: {}",
                text(&data["request"]).unwrap_or_default(),
                said("tool")
            );
            if let Some(detail) = text(&data["detail"]).filter(|detail| !detail.is_empty()) {
                body.push_str(&format!(" ({detail})"));
            }
            body.push_str(&format!(" options: {}", options.join(", ")));
            body
        }
        "answered" => {
            let mut body = format!(
                "answered {} by {}: {}",
                text(&data["request"]).unwrap_or_default(),
                said("by"),
                said("option")
            );
            if let Some(reason) = text(&data["reason"]).filter(|reason| !reason.is_empty()) {
                body.push_str(&format!(" ({reason})"));
            }
            body
        }
        "attached" | "detached" => format!("{} {kind}", said("person")),
        "interrupted" => format!("interrupted by {}", said("by")),
        "ready" => format!(
            "ready: busy {}, attached {}, last {}",
            data["busy"], data["attached"], data["last"]
        ),
        "closed" => format!("closed: {}", said("reason")),
        "error" => format!("error: {}", said("reason")),
        _ => format!("{kind}: {data}"),
    };
    format!("[{seq}] {}", plain(&body))
}

/// A JSON string as text, a number or boolean as its digits or word, anything else compactly.
fn text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

/// An error frame as `code: message`.
fn problem(frame: &Value) -> String {
    plain(&format!(
        "{}: {}",
        text(&frame["code"]).unwrap_or_else(|| "error".to_owned()),
        text(&frame["message"]).unwrap_or_default()
    ))
}

/// One line with nothing a terminal would act on: a newline shows as `\n`, any other control
/// character as U+FFFD.
fn plain(value: &str) -> String {
    value
        .chars()
        .fold(String::with_capacity(value.len()), |mut line, character| {
            match character {
                '\n' => line.push_str("\\n"),
                character if character.is_control() => line.push('\u{fffd}'),
                character => line.push(character),
            }
            line
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn typed_lines_become_requests() {
        for (line, expected) in [
            (
                "  what is G-1?  ",
                json!({"type": "prompt", "text": "what is G-1?"}),
            ),
            (
                "//usr is a path",
                json!({"type": "prompt", "text": "/usr is a path"}),
            ),
            (
                "/answer 7 once",
                json!({"type": "answer", "request": 7, "option": "once"}),
            ),
            (
                "/allow 3",
                json!({"type": "answer", "request": 3, "option": "allow"}),
            ),
            (
                "/refuse 3",
                json!({"type": "answer", "request": 3, "option": "refuse"}),
            ),
            ("/interrupt", json!({"type": "interrupt"})),
        ] {
            let Input::Send(request) = parse_line(line) else {
                panic!("{line:?} did not produce a request");
            };
            assert_eq!(serde_json::to_value(request).unwrap(), expected, "{line:?}");
        }
        assert_eq!(parse_line("/detach"), Input::Detach);
        assert_eq!(parse_line("   "), Input::Blank);
        for bad in ["/allow", "/allow x", "/nope", "/answer 1"] {
            assert!(matches!(parse_line(bad), Input::Bad(_)), "{bad}");
        }
    }

    #[test]
    fn frames_print_as_one_line_each() {
        let line = |kind: &str, data: Value| {
            frame_line(&json!({"seq": 4, "at": 1.0, "kind": kind, "data": data}))
        };
        assert_eq!(
            line("event", json!({"kind": "tool", "text": "Run a\ncommand"})),
            r"[4] tool: Run a\ncommand"
        );
        assert_eq!(
            line("prompt", json!({"from": "ada", "text": "hi"})),
            "[4] prompt from ada: hi"
        );
        assert_eq!(
            line("turn", json!({"state": "begun", "by": "ada"})),
            "[4] turn begun by ada"
        );
        assert_eq!(
            line(
                "permission",
                json!({"request": 7, "tool": "Bash", "detail": "ls",
                       "options": [{"id": "allow", "label": "Allow"}, {"id": "refuse", "label": "refuse"}]})
            ),
            "[4] permission 7: Bash (ls) options: allow (Allow), refuse"
        );
        assert_eq!(
            frame_line(
                &json!({"kind": "ready", "data": {"busy": false, "attached": 2, "last": 9}})
            ),
            "[-] ready: busy false, attached 2, last 9"
        );
        assert_eq!(line("future", json!({"a": 1})), r#"[4] future: {"a":1}"#);
    }

    /// A frame as the Station sends it, printed.
    fn shown(text: &str) -> String {
        frame_line(&serde_json::from_str::<Value>(text).unwrap())
    }

    #[test]
    fn frames_of_every_kind_print_as_the_station_sends_them() {
        let frame = |kind: &str, data: &str| {
            shown(&format!(
                r#"{{"seq":5,"at":2.0,"kind":"{kind}","data":{data}}}"#
            ))
        };
        for (kind, data, line) in [
            (
                "event",
                r#"{"kind":"tool","text":"Run a\ncommand","tools":["Bash","Read"]}"#,
                r"[5] tool: Run a\ncommand [tools: Bash, Read]",
            ),
            (
                "event",
                r#"{"kind":"message","text":null,"tools":[]}"#,
                "[5] message: ",
            ),
            (
                "prompt",
                r#"{"from":"ada","text":"hi"}"#,
                "[5] prompt from ada: hi",
            ),
            (
                "turn",
                r#"{"state":"ended","by":"ada"}"#,
                "[5] turn ended by ada",
            ),
            (
                "permission",
                r#"{"request":7,"tool":"Bash","options":[{"id":"allow","label":"Allow"},{"id":"refuse","label":"refuse"}],"detail":{"kind":"execute","input":{"command":"ls"}}}"#,
                r#"[5] permission 7: Bash ({"kind":"execute","input":{"command":"ls"}}) options: allow (Allow), refuse"#,
            ),
            (
                "permission",
                r#"{"request":8,"tool":"Read","options":[],"detail":{"kind":null,"input":null}}"#,
                r#"[5] permission 8: Read ({"kind":null,"input":null}) options: "#,
            ),
            (
                "answered",
                r#"{"request":7,"by":"ada","option":"allow"}"#,
                "[5] answered 7 by ada: allow",
            ),
            (
                "answered",
                r#"{"request":8,"by":null,"option":null,"reason":"timeout"}"#,
                "[5] answered 8 by :  (timeout)",
            ),
            (
                "attached",
                r#"{"person":"ada","client":"c1"}"#,
                "[5] ada attached",
            ),
            (
                "detached",
                r#"{"person":"ada","client":"c1"}"#,
                "[5] ada detached",
            ),
            ("interrupted", r#"{"by":"ada"}"#, "[5] interrupted by ada"),
            (
                "ready",
                r#"{"busy":true,"attached":{"c1":"ada","c2":"bob"},"last":9}"#,
                r#"[5] ready: busy true, attached {"c1":"ada","c2":"bob"}, last 9"#,
            ),
            ("closed", r#"{"reason":"done"}"#, "[5] closed: done"),
            (
                "error",
                r#"{"reason":"boom","refused":"prompt","id":3}"#,
                "[5] error: boom",
            ),
            ("accepted", r#"{"id":3}"#, r#"[5] accepted: {"id":3}"#),
            ("future", r#"{"a":[1,2]}"#, r#"[5] future: {"a":[1,2]}"#),
        ] {
            assert_eq!(frame(kind, data), line, "{kind} {data}");
        }
        assert_eq!(
            shown(r#"{"at":2.0,"kind":"closed","data":{"reason":"x"}}"#),
            "[-] closed: x"
        );
    }

    #[test]
    fn an_error_code_is_shown_as_the_gateway_sent_it() {
        assert_eq!(
            problem(&json!({"type": "error", "code": "gone", "message": "dropped"})),
            "gone: dropped"
        );
        assert_eq!(
            problem(&json!({"code": "some_future_code", "message": "x"})),
            "some_future_code: x"
        );
    }

    #[test]
    fn the_hello_carries_the_token_and_the_target() {
        assert_eq!(
            serde_json::to_value(Target::Charge("m".to_owned()).hello("t", Some(5))).unwrap(),
            json!({"type": "hello", "token": "t", "charge": "m", "after": 5})
        );
        assert_eq!(
            serde_json::to_value(
                Target::Mission {
                    operation: "G".to_owned(),
                    mission: "x".to_owned()
                }
                .hello("t", None)
            )
            .unwrap(),
            json!({"type": "hello", "token": "t", "mission": {"operation": "G", "mission": "x"}})
        );
    }
}
