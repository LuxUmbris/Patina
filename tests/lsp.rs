use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const URI: &str = "file:///unsaved%20buffer.ptn";
const TIMEOUT: Duration = Duration::from_secs(15);

struct Client {
    child: Child,
    stdin: ChildStdin,
    messages: Receiver<Value>,
    next_id: i32,
}

impl Client {
    fn launch() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_patina-lsp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (send, messages) = mpsc::channel();
        // Decode frames independently of the library used by the server.
        std::thread::spawn(move || {
            loop {
                let mut header = String::new();
                if stdout.read_line(&mut header).unwrap() == 0 {
                    break;
                }
                let length: usize = header
                    .strip_prefix("Content-Length: ")
                    .unwrap()
                    .trim_end()
                    .parse()
                    .unwrap();
                let mut separator = String::new();
                stdout.read_line(&mut separator).unwrap();
                assert_eq!(separator, "\r\n");
                let mut bytes = vec![0; length];
                std::io::Read::read_exact(&mut stdout, &mut bytes).unwrap();
                if send.send(serde_json::from_slice(&bytes).unwrap()).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin,
            messages,
            next_id: 0,
        }
    }

    fn send(&mut self, message: Value) {
        let bytes = serde_json::to_vec(&message).unwrap();
        write!(self.stdin, "Content-Length: {}\r\n\r\n", bytes.len()).unwrap();
        self.stdin.write_all(&bytes).unwrap();
        self.stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let reply = self.receive();
        assert_eq!(reply["id"], id, "{reply}");
        reply
    }

    fn receive(&self) -> Value {
        let message = self
            .messages
            .recv_timeout(TIMEOUT)
            .expect("missing LSP frame");
        assert_eq!(message["jsonrpc"], "2.0");
        message
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let reply = self.request(method, params);
        assert!(reply.get("error").is_none(), "{reply}");
        reply
            .get("result")
            .expect("missing response result")
            .clone()
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn initialize(&mut self) -> Value {
        let init = self.result(
            "initialize",
            json!({"capabilities": {"textDocument": {
                "hover": {"contentFormat": ["markdown", "plaintext"]},
                "documentSymbol": {"hierarchicalDocumentSymbolSupport": true}
            }}}),
        );
        self.notify("initialized", json!({}));
        init
    }

    fn open(&mut self, language: &str, text: &str) -> Value {
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument": {
                "uri": URI, "languageId": language, "version": 1, "text": text
            }}),
        );
        self.diagnostics(Some(1))
    }

    fn change(&mut self, version: i32, changes: Value) -> Value {
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": {"uri": URI, "version": version}, "contentChanges": changes
            }),
        );
        self.diagnostics(Some(version))
    }

    fn diagnostics(&self, version: Option<i32>) -> Value {
        let message = self.receive();
        assert_eq!(
            message["method"], "textDocument/publishDiagnostics",
            "{message}"
        );
        assert_eq!(message["params"]["uri"], URI);
        assert_eq!(message["params"]["version"], json!(version));
        message["params"]["diagnostics"].clone()
    }

    fn at(&mut self, method: &str, line: u32, character: u32) -> Value {
        self.result(
            method,
            json!({"textDocument": {"uri": URI}, "position": {
                "line": line, "character": character
            }}),
        )
    }

    fn exit(&mut self, status: i32) {
        self.notify("exit", Value::Null);
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(result) = self.child.try_wait().unwrap() {
                assert_eq!(result.code(), Some(status));
                break;
            }
            assert!(
                Instant::now() < deadline,
                "server did not exit while stdin was open"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn shutdown(&mut self) {
        assert!(self.result("shutdown", Value::Null).is_null());
        assert_eq!(
            self.request("textDocument/hover", Value::Null)["error"]["code"],
            -32600
        );
        self.exit(0);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn stdio_lifecycle_and_capabilities() {
    let mut client = Client::launch();
    assert_eq!(
        client.request("textDocument/hover", Value::Null)["error"]["code"],
        -32002
    );
    let init = client.initialize();
    assert_eq!(init["serverInfo"]["name"], "patina-lsp");
    let caps = &init["capabilities"];
    assert_eq!(caps["positionEncoding"], "utf-16");
    assert_eq!(caps["textDocumentSync"]["change"], 2);
    assert_eq!(caps["textDocumentSync"]["openClose"], true);
    for key in [
        "hoverProvider",
        "definitionProvider",
        "documentSymbolProvider",
    ] {
        assert_eq!(caps[key], true);
    }
    assert_eq!(
        client.request("patina/unknown", Value::Null)["error"]["code"],
        -32601
    );
    assert_eq!(
        client.request("textDocument/hover", Value::Null)["error"]["code"],
        -32602
    );
    client.shutdown();

    let mut client = Client::launch();
    client.initialize();
    client.exit(1);
}

#[test]
fn rust_analysis_resolves_inferred_method_and_nested_symbols() {
    let mut client = Client::launch();
    client.initialize();
    let text = concat!(
        "mod things {\n",
        "    pub struct Thing;\n",
        "    impl Thing {\n",
        "        /// Returns the answer.\n",
        "        pub fn answer(&self) -> u32 { 42 }\n",
        "    }\n",
        "}\n",
        "fn answer() -> bool { false }\n",
        "fn demo() { let t = things::Thing; let answer = t.answer(); answer; }\n",
    );
    assert_eq!(client.open("rust", text), json!([]));
    let position = text.lines().nth(8).unwrap().find("t.answer").unwrap() as u32 + 3;
    let hover = client.at("textDocument/hover", 8, position);
    let docs = hover["contents"]["value"].as_str().unwrap();
    assert!(
        docs.contains("Returns the answer.") && docs.contains("-> u32"),
        "{hover}"
    );
    let definition = client.at("textDocument/definition", 8, position);
    assert_eq!(
        definition,
        json!([{"uri": URI, "range": {
            "start": {"line": 4, "character": 15}, "end": {"line": 4, "character": 21}
        }}])
    );
    let symbols = client.result(
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": URI}}),
    );
    assert_eq!(symbols[0]["name"], "things");
    assert_eq!(symbols[0]["children"][0]["name"], "Thing");
    assert_eq!(symbols[0]["children"][1]["children"][0]["name"], "answer");
    client.shutdown();
}

#[test]
fn patina_extensions_have_original_ranges_and_live_diagnostics() {
    let mut client = Client::launch();
    client.initialize();
    let text = concat!(
        "pub newtype Count = u32;\r\n",
        "fn inc(n: u32) -> out: u32\r\n",
        "requires: n < 100,\r\n",
        "ensures: out > n,\r\n",
        "{ ensure: n < 100; n + 1 }\r\n",
        "fn use_it() { let _ = \"🚀\"; inc(1); }\r\n",
    );
    assert_eq!(client.open("patina", text), json!([]));
    let symbols = client.result(
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": URI}}),
    );
    assert_eq!(symbols[0]["name"], "Count");
    assert_eq!(symbols[0]["detail"], "pub newtype Count = u32;");
    assert_eq!(
        symbols[0]["selectionRange"]["start"],
        json!({"line": 0, "character": 12})
    );
    let call_line = text.lines().nth(5).unwrap();
    let col = call_line[..call_line.find("inc").unwrap()]
        .encode_utf16()
        .count() as u32;
    let hover = client.at("textDocument/hover", 5, col + 1);
    let docs = hover["contents"]["value"].as_str().unwrap();
    for expected in ["out: u32", "requires: n < 100", "ensures: out > n"] {
        assert!(docs.contains(expected), "{hover}");
    }
    let definition = client.at("textDocument/definition", 5, col + 1);
    assert_eq!(
        definition,
        json!([{"uri": URI, "range": {
            "start": {"line": 1, "character": 3}, "end": {"line": 1, "character": 6}
        }}])
    );
    assert_eq!(
        client.at("textDocument/definition", 4, 10)[0]["range"]["start"],
        json!({"line": 1, "character": 7})
    );

    // Both edits are applied in sequence; the second range is in the replaced buffer.
    let invalid = client.change(2, json!([
        {"text": "fn main() { let _ = \"🚀\"; }\r\n"},
        {"range": {"start": {"line": 0, "character": 26}, "end": {"line": 0, "character": 26}}, "text": "`"}
    ]));
    assert_eq!(
        invalid[0]["range"],
        json!({
            "start": {"line": 0, "character": 26}, "end": {"line": 0, "character": 27}
        })
    );
    assert_eq!(invalid[0]["severity"], 1);
    assert_eq!(invalid[0]["source"], "patina");
    let purity = client.change(3, json!([{"text": "fn main() { ensure: unproven(); }\n"}]));
    assert_eq!(
        purity[0]["message"],
        "call to `unproven` is not proven pure"
    );
    assert_eq!(
        purity[0]["range"],
        json!({
            "start": {"line": 0, "character": 20}, "end": {"line": 0, "character": 28}
        })
    );
    assert_eq!(
        client.change(4, json!([{"text": "fn main() {}\n"}])),
        json!([])
    );
    client.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": URI}}),
    );
    assert_eq!(client.diagnostics(None), json!([]));
    assert!(client.at("textDocument/hover", 0, 4).is_null());
    client.shutdown();
}

#[test]
fn patina_semantic_navigation_maps_lowered_newtypes_to_source() {
    let mut client = Client::launch();
    client.initialize();
    let text = concat!(
        "/// A sample count.\n",
        "pub newtype Count = u32;\n",
        "fn demo() { let n = Count::new(1); let _ = n; }\n",
    );
    assert_eq!(client.open("patina", text), json!([]));
    let hover = client.at("textDocument/hover", 2, 43);
    assert!(
        hover["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("let n: Count"),
        "{hover}"
    );
    let definition = client.at("textDocument/definition", 2, 22);
    assert_eq!(
        definition,
        json!([{"uri": URI, "range": {
            "start": {"line": 1, "character": 12}, "end": {"line": 1, "character": 17}
        }}])
    );
    assert!(client.at("textDocument/definition", 2, 28).is_null());
    client.shutdown();
}
