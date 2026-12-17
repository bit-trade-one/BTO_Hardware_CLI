//! ADIR01P を、実行ファイルとモックの基板（BTO_HARDWARE_ADIR01P_MOCK）で動かす結合テスト。
//! 旧 bto_adir01p の tests/cli.rs を移したもの（`bto_hardware adir01p ...` と `adir01p_*` のツール名に読み替えている）。

mod common;

use std::process::{Command, Output};

use common::{ADIR01P_MOCK, BROKEN, HttpMcp, Mcp, SIGNALS, TOKEN, initialize_body, json_of};
use serde_json::{Value, json};

/// `bto_hardware adir01p` まで入れたコマンド
fn command(mock: &str) -> Command {
    let mut c = common::command(&[(ADIR01P_MOCK, mock)]);
    c.arg("adir01p");
    c
}

fn run(mock: &str, args: &[&str]) -> Output {
    command(mock).args(args).output().unwrap()
}

/// `bto_hardware <args>` を実行する（mcp など）
fn run_top(mock: &str, args: &[&str]) -> Output {
    common::run(&[(ADIR01P_MOCK, mock)], args)
}

fn slots(v: &Value, key: &str) -> Vec<u64> {
    v[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["slot"].as_u64().unwrap())
        .collect()
}

#[test]
fn list_probe_version() {
    let o = run("2", &["list", "--json"]);
    assert!(o.status.success());
    let devs = json_of(&o)["devices"].as_array().unwrap().clone();
    assert_eq!(devs.len(), 2);
    assert_eq!(devs[0]["model"], "ADIR01P");
    assert_eq!(devs[0]["pid"], "0x003A");
    assert_eq!(devs[0]["firmware"], "mock");

    assert_eq!(run("1", &["probe", "-q"]).status.code(), Some(0));
    assert_eq!(run("", &["probe", "-q"]).status.code(), Some(1));
    assert_eq!(
        run("1", &["probe", "-q", "-d", "mock://other"])
            .status
            .code(),
        Some(1)
    );

    let v = json_of(&run("1", &["version", "--json"]));
    assert_eq!(v["cli"], env!("CARGO_PKG_VERSION"));
    assert_eq!(v["devices"][0]["firmware"], "mock");
}

#[test]
fn signals_listing() {
    let o = run("", &["signals", "-s", SIGNALS, "--json"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
    let v = json_of(&o);
    assert_eq!(slots(&v, "signals"), [1, 3, 5]);
    assert_eq!(v["signals"][0]["name"], "照明");
    assert_eq!(v["signals"][0]["pairs"], 20);
    assert_eq!(v["signals"][1]["name"], "say \"hi\"");
    assert_eq!(v["signals"][1]["freq"], 40000);

    // 環境変数でも指定できる
    let o = command("")
        .args(["signals"])
        .env("BTO_HARDWARE_ADIR01P_SIGNALS", SIGNALS)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("テレビ電源"), "{out}");
    assert!(out.contains("38 kHz"), "{out}");
}

#[test]
fn ir_alias() {
    let o = run_top("1", &["ir", "-s", SIGNALS, "send", "5", "--json"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(slots(&json_of(&o), "sent"), [5]);
}

#[test]
fn send_by_slot_and_name() {
    let o = run("1", &["send", "5", "-s", SIGNALS, "--json"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
    let v = json_of(&o);
    assert_eq!(slots(&v, "sent"), [5]);
    assert_eq!(v["device"]["firmware"], "mock");

    let o = run(
        "1",
        &[
            "send",
            "照明",
            "say \"hi\"",
            "--repeat",
            "2",
            "--gap",
            "0",
            "-s",
            SIGNALS,
            "--json",
        ],
    );
    assert_eq!(slots(&json_of(&o), "sent"), [1, 3, 1, 3]);

    let o = run("1", &["send", "テレビ電源", "-s", SIGNALS]);
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("送信しました: 5 テレビ電源"), "{out}");
    assert!(
        run("1", &["send", "1", "-s", SIGNALS, "-q"])
            .stdout
            .is_empty()
    );
}

#[test]
fn errors_and_exit_codes() {
    // 信号ファイルの指定なし
    let o = run("1", &["send", "1", "--json"]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(json_of(&o)["error"]["code"], "INVALID_ARGUMENT");
    // 空のスロット・ない名前
    let o = run("1", &["send", "2", "-s", SIGNALS, "--json"]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(json_of(&o)["error"]["code"], "SIGNAL_NOT_FOUND");
    let o = run("1", &["send", "エアコン", "-s", SIGNALS, "--json"]);
    assert_eq!(json_of(&o)["error"]["code"], "SIGNAL_NOT_FOUND");
    // 壊れたファイル・ないファイル
    let o = run("1", &["signals", "-s", BROKEN, "--json"]);
    assert_eq!(o.status.code(), Some(2));
    let v = json_of(&o);
    assert_eq!(v["error"]["code"], "SIGNAL_FILE_ERROR");
    assert!(v["error"]["message"].as_str().unwrap().contains("2 行目"));
    let o = run("1", &["signals", "-s", "no-such-file.csv", "--json"]);
    assert_eq!(json_of(&o)["error"]["code"], "SIGNAL_FILE_ERROR");
    // 範囲外の回数・間隔
    assert_eq!(
        run("1", &["send", "1", "--repeat", "21", "-s", SIGNALS])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        run("1", &["send", "1", "--gap", "10001", "-s", SIGNALS])
            .status
            .code(),
        Some(2)
    );
    // 未接続・複数台で指定なし
    let o = run("", &["send", "1", "-s", SIGNALS, "--json"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(json_of(&o)["error"]["code"], "DEVICE_NOT_FOUND");
    let o = run("2", &["send", "1", "-s", SIGNALS]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("--device"));
    // 学習や受信のコマンドはない
    assert_eq!(run("1", &["learn"]).status.code(), Some(2));
}

#[test]
fn device_selection() {
    let o = run(
        "2",
        &[
            "send",
            "1",
            "-d",
            "mock://ADIR01P/2",
            "-s",
            SIGNALS,
            "--json",
        ],
    );
    assert!(o.status.success());
    assert_eq!(json_of(&o)["device"]["path"], "mock://ADIR01P/2");

    let o = command("2")
        .args(["send", "1", "-s", SIGNALS, "--json"])
        .env("BTO_HARDWARE_ADIR01P_DEVICE", "mock://ADIR01P/1")
        .output()
        .unwrap();
    assert_eq!(json_of(&o)["device"]["path"], "mock://ADIR01P/1");
}

// ---------------------------------------------------------------------------
// MCP

/// ADIR01P だけを公開した MCP サーバー（stdio）
fn mcp(mock: &str, extra: &[&str]) -> Mcp {
    let mut args = vec!["--products", "adir01p"];
    args.extend_from_slice(extra);
    Mcp::start(&[(ADIR01P_MOCK, mock)], &args)
}

#[test]
fn mcp_tools() {
    let mut m = mcp("1", &["--adir01p-signals", SIGNALS]);
    assert_eq!(
        m.tool_names(),
        [
            "adir01p_list_signals",
            "adir01p_send_signal",
            "list_devices"
        ]
    );

    let r = m.call("adir01p_list_signals", json!({}));
    assert_eq!(slots(&r["structuredContent"], "signals"), [1, 3, 5]);
    assert!(
        r["structuredContent"]["signals"][0]
            .get("allowed")
            .is_none()
    );

    // 記憶番号は数でも文字列でもよい
    let r = m.call("adir01p_send_signal", json!({"signal": 5}));
    assert_ne!(r["isError"], true, "{r}");
    assert_eq!(slots(&r["structuredContent"], "sent"), [5]);
    let r = m.call(
        "adir01p_send_signal",
        json!({"signal": "照明", "repeat": 2, "gap_ms": 0}),
    );
    assert_eq!(slots(&r["structuredContent"], "sent"), [1, 1]);

    // エラーはツールのエラーとして返る
    let r = m.call("adir01p_send_signal", json!({"signal": "2"}));
    assert_eq!(r["isError"], true);
    assert_eq!(r["structuredContent"]["error"]["code"], "SIGNAL_NOT_FOUND");
    let r = m.call("adir01p_send_signal", json!({"signal": 1, "repeat": 0}));
    assert_eq!(r["structuredContent"]["error"]["code"], "INVALID_ARGUMENT");

    let r = m.call("list_devices", json!({}));
    assert_eq!(r["structuredContent"]["devices"][0]["firmware"], "mock");
    assert_eq!(r["structuredContent"]["devices"][0]["product"], "adir01p");
}

#[test]
fn mcp_without_signal_file() {
    let mut m = mcp("1", &[]);
    let r = m.call("adir01p_list_signals", json!({}));
    assert_eq!(r["isError"], true);
    assert_eq!(r["structuredContent"]["error"]["code"], "INVALID_ARGUMENT");
}

#[test]
fn mcp_signal_file_from_env() {
    let mut m = Mcp::start(
        &[
            (ADIR01P_MOCK, "1"),
            ("BTO_HARDWARE_ADIR01P_SIGNALS", SIGNALS),
        ],
        &[],
    );
    let r = m.call("adir01p_list_signals", json!({}));
    assert_eq!(slots(&r["structuredContent"], "signals"), [1, 3, 5]);
}

#[test]
fn mcp_read_only() {
    let mut m = mcp("1", &["--adir01p-signals", SIGNALS, "--read-only"]);
    assert_eq!(m.tool_names(), ["adir01p_list_signals", "list_devices"]);
}

#[test]
fn mcp_allow_signals() {
    let mut m = mcp(
        "1",
        &[
            "--adir01p-signals",
            SIGNALS,
            "--adir01p-allow-signals",
            "1,テレビ電源",
        ],
    );
    let r = m.call("adir01p_list_signals", json!({}));
    let allowed: Vec<bool> = r["structuredContent"]["signals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["allowed"].as_bool().unwrap())
        .collect();
    assert_eq!(allowed, [true, false, true]);

    assert_ne!(
        m.call("adir01p_send_signal", json!({"signal": "照明"}))["isError"],
        true
    );
    assert_ne!(
        m.call("adir01p_send_signal", json!({"signal": 5}))["isError"],
        true
    );
    let r = m.call("adir01p_send_signal", json!({"signal": 3}));
    assert_eq!(r["isError"], true);
    assert_eq!(r["structuredContent"]["error"]["code"], "INVALID_ARGUMENT");
}

#[test]
fn mcp_device_argument() {
    let mut m = mcp("2", &["--adir01p-signals", SIGNALS]);
    let r = m.call("adir01p_send_signal", json!({"signal": 1}));
    assert_eq!(r["structuredContent"]["error"]["code"], "AMBIGUOUS_DEVICE");
    let r = m.call(
        "adir01p_send_signal",
        json!({"signal": 1, "device": "mock://ADIR01P/2"}),
    );
    assert_eq!(r["structuredContent"]["device"]["path"], "mock://ADIR01P/2");
}

// ---------------------------------------------------------------------------
// MCP（Streamable HTTP）

fn http(mock: &str, extra: &[&str]) -> HttpMcp {
    let mut args = vec!["--products", "adir01p"];
    args.extend_from_slice(extra);
    HttpMcp::start(&[(ADIR01P_MOCK, mock)], &args)
}

#[test]
fn mcp_http_requires_token() {
    // トークンなしでは起動しない
    let o = run_top("1", &["mcp", "--http", "127.0.0.1:0"]);
    assert_eq!(o.status.code(), Some(2));
    // 短いトークンも受け付けない
    let o = run_top("1", &["mcp", "--http", "127.0.0.1:0", "--token", "short"]);
    assert_eq!(o.status.code(), Some(2));
    // --no-auth は --http なしでは使えない
    let o = run_top("1", &["mcp", "--no-auth"]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn mcp_token_env_does_not_break_other_modes() {
    // BTO_HARDWARE_TOKEN が設定された環境でも、stdio の MCP サーバーはそのまま動く
    let mut m = Mcp::start(&[(ADIR01P_MOCK, "1"), ("BTO_HARDWARE_TOKEN", TOKEN)], &[]);
    assert!(m.tool_names().contains(&"adir01p_send_signal".to_string()));

    // --no-auth を付ければ、環境変数のトークンは使わない
    let m = HttpMcp::start(
        &[(ADIR01P_MOCK, "1"), ("BTO_HARDWARE_TOKEN", TOKEN)],
        &["--no-auth"],
    );
    assert_eq!(m.post("/mcp", &[], &initialize_body()).0, 200);
}

#[test]
fn mcp_http_auth() {
    let m = http("1", &["--token", TOKEN]);
    let init = initialize_body();
    let bearer = format!("Bearer {TOKEN}");

    // Bearer ヘッダー
    let (status, body) = m.post("/mcp", &[("Authorization", &bearer)], &init);
    assert_eq!(status, 200, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["result"]["serverInfo"]["name"], "bto_hardware");
    // パスのトークン
    let (status, _) = m.post(&format!("/mcp/{TOKEN}"), &[], &init);
    assert_eq!(status, 200);

    // 認証なし・違うトークンは通さない
    assert_eq!(m.post("/mcp", &[], &init).0, 401);
    assert_eq!(
        m.post(
            "/mcp",
            &[("Authorization", "Bearer wrong-token-0123456789")],
            &init
        )
        .0,
        401
    );
    assert_eq!(m.post("/mcp/wrong-token-0123456789", &[], &init).0, 404);
    // ほかのパスは 404（OAuth のメタデータを探しに来ても 401 にしない）
    assert_eq!(
        m.post("/.well-known/oauth-protected-resource", &[], "").0,
        404
    );
}

#[test]
fn mcp_http_allowed_host() {
    let m = http(
        "1",
        &["--token", TOKEN, "--allowed-host", "example.ngrok-free.app"],
    );
    let path = format!("/mcp/{TOKEN}");
    let init = initialize_body();
    // ngrok は公開ドメインを Host のまま転送してくる
    let (status, _) = m.post(&path, &[("Host", "example.ngrok-free.app")], &init);
    assert_eq!(status, 200);
    let (status, _) = m.post(&path, &[("Host", "evil.example")], &init);
    assert_eq!(status, 403);
}

#[test]
fn mcp_http_tools() {
    let mut m = http(
        "1",
        &[
            "--token",
            TOKEN,
            "--adir01p-signals",
            SIGNALS,
            "--adir01p-allow-signals",
            "5",
        ],
    );
    let r = m.call("adir01p_send_signal", json!({"signal": 5}));
    assert_eq!(slots(&r["structuredContent"], "sent"), [5], "{r}");
    // --adir01p-allow-signals は HTTP でも効く
    let r = m.call("adir01p_send_signal", json!({"signal": 1}));
    assert_eq!(r["isError"], true);
}
