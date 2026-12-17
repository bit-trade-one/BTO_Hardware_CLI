//! 結合テストの共通部分。実行ファイルをモックの基板で動かし、MCP（stdio / Streamable HTTP）で話す。
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

pub const BIN: &str = env!("CARGO_BIN_EXE_bto_hardware");
pub const TOKEN: &str = "test-token-0123456789";
pub const ADUBRU_MOCK: &str = "BTO_HARDWARE_ADUBRU_MOCK";
pub const ADIR01P_MOCK: &str = "BTO_HARDWARE_ADIR01P_MOCK";
pub const SIGNALS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/signals.csv");
pub const BROKEN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/broken.csv");

/// `BTO_HARDWARE_*` を消し、`envs` を足したコマンド。
/// 実機に触らないよう、モックの環境変数（`*_MOCK`）が 1 つもなければテストを失敗させる。
pub fn command(envs: &[(&str, &str)]) -> Command {
    assert!(
        envs.iter().any(|(k, _)| k.ends_with("_MOCK")),
        "テストではモックの環境変数を必ず指定する"
    );
    let mut c = Command::new(BIN);
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("BTO_HARDWARE_") {
            c.env_remove(k);
        }
    }
    c.envs(envs.iter().copied());
    c
}

pub fn run(envs: &[(&str, &str)], args: &[&str]) -> Output {
    command(envs).args(args).output().unwrap()
}

pub fn json_of(o: &Output) -> Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|_| {
        panic!(
            "JSON ではありません: {}",
            String::from_utf8_lossy(&o.stdout)
        )
    })
}

fn sorted_names(list_result: &Value) -> Vec<String> {
    let mut names: Vec<String> = list_result["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    names
}

pub fn initialize_params() -> Value {
    json!({
        "protocolVersion": "2025-06-18",
        "capabilities": {},
        "clientInfo": {"name": "test", "version": "0"}
    })
}

pub fn initialize_body() -> String {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": initialize_params()})
        .to_string()
}

// ---------------------------------------------------------------------------
// MCP（stdio）

pub struct Mcp {
    child: std::process::Child,
    out: BufReader<std::process::ChildStdout>,
    next_id: u64,
    /// initialize の結果
    pub init: Value,
}

impl Mcp {
    pub fn start(envs: &[(&str, &str)], extra: &[&str]) -> Mcp {
        let mut child = command(envs)
            .arg("mcp")
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut m = Mcp {
            child,
            out,
            next_id: 1,
            init: Value::Null,
        };
        m.init = m.request("initialize", initialize_params());
        assert_eq!(m.init["serverInfo"]["name"], "bto_hardware");
        m.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        m
    }

    fn send(&mut self, v: &Value) {
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{v}").unwrap();
        stdin.flush().unwrap();
    }

    /// 要求を送って応答を返す（result か error を含む JSON-RPC の応答全体）
    pub fn raw_request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let mut line = String::new();
            assert!(
                self.out.read_line(&mut line).unwrap() > 0,
                "MCP サーバーが終了しました"
            );
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == id {
                return v;
            }
        }
    }

    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let v = self.raw_request(method, params);
        v.get("result")
            .cloned()
            .unwrap_or_else(|| panic!("エラー応答: {v}"))
    }

    pub fn call(&mut self, name: &str, args: Value) -> Value {
        self.request("tools/call", json!({"name": name, "arguments": args}))
    }

    pub fn tool_names(&mut self) -> Vec<String> {
        sorted_names(&self.request("tools/list", json!({})))
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------------------------------------------------------------------------
// MCP（Streamable HTTP）

pub struct HttpMcp {
    child: std::process::Child,
    /// 127.0.0.1:ポート
    pub addr: String,
    next_id: u64,
}

impl HttpMcp {
    pub fn start(envs: &[(&str, &str)], extra: &[&str]) -> HttpMcp {
        let mut child = command(envs)
            .args(["mcp", "--http", "127.0.0.1:0"])
            .args(extra)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // 1 行目に「http://127.0.0.1:ポート/mcp で待ち受けています」と出る
        let mut line = String::new();
        let mut err = BufReader::new(child.stderr.take().unwrap());
        err.read_line(&mut line).unwrap();
        // 残りも読み続ける（パイプを閉じると、サーバーが stderr に書いたときに失敗する）
        std::thread::spawn(move || std::io::copy(&mut err, &mut std::io::sink()));
        let addr = line
            .split("http://")
            .nth(1)
            .and_then(|s| s.split("/mcp").next())
            .unwrap_or_else(|| panic!("待ち受けのアドレスがわかりません: {line}"))
            .to_string();
        HttpMcp {
            child,
            addr,
            next_id: 1,
        }
    }

    /// HTTP/1.0 で POST し、ステータスと本文を返す（応答の後に接続が閉じるので、本文は最後まで読めばよい）
    pub fn post(&self, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
        use std::io::Read;
        let mut s = std::net::TcpStream::connect(&self.addr).unwrap();
        let mut req = format!(
            "POST {path} HTTP/1.0\r\nContent-Type: application/json\r\n\
             Accept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2025-06-18\r\n\
             Content-Length: {}\r\n",
            body.len()
        );
        if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
            req.push_str(&format!("Host: {}\r\n", self.addr));
        }
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);
        s.write_all(req.as_bytes()).unwrap();
        let mut res = String::new();
        s.read_to_string(&mut res).unwrap();
        let status = res
            .split(' ')
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or_else(|| panic!("HTTP の応答ではありません: {res}"));
        let body = res.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("");
        (status, body.to_string())
    }

    /// `path` に JSON-RPC の要求を送り、result を返す
    pub fn request_at(
        &mut self,
        path: &str,
        headers: &[(&str, &str)],
        method: &str,
        params: Value,
    ) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let body = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let (status, res) = self.post(path, headers, &body.to_string());
        assert_eq!(status, 200, "{res}");
        let v: Value = serde_json::from_str(&res).unwrap();
        v.get("result")
            .cloned()
            .unwrap_or_else(|| panic!("エラー応答: {v}"))
    }

    /// /mcp/<トークン> にツール呼び出しを送り、result を返す
    pub fn call(&mut self, name: &str, args: Value) -> Value {
        self.request_at(
            &format!("/mcp/{TOKEN}"),
            &[],
            "tools/call",
            json!({"name": name, "arguments": args}),
        )
    }

    pub fn tool_names(&mut self) -> Vec<String> {
        sorted_names(&self.request_at(&format!("/mcp/{TOKEN}"), &[], "tools/list", json!({})))
    }
}

impl Drop for HttpMcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
