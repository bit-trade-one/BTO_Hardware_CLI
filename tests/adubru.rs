//! ADUBRU を、実行ファイルとモックの基板（BTO_HARDWARE_ADUBRU_MOCK）で動かす結合テスト。
//! 旧 bto_adubru の tests/cli.rs を移したもの（`bto_hardware adubru ...` と `adubru_*` のツール名に読み替えている）。

mod common;

use std::process::Output;
use std::thread::sleep;
use std::time::Duration;

use common::{ADUBRU_MOCK, HttpMcp, Mcp, TOKEN, command, initialize_body, json_of};
use serde_json::{Value, json};

/// `bto_hardware adubru <args>` を実行する
fn run(mock: &str, args: &[&str]) -> Output {
    command(&[(ADUBRU_MOCK, mock)])
        .arg("adubru")
        .args(args)
        .output()
        .unwrap()
}

/// `bto_hardware <args>` を実行する（mcp など）
fn run_top(mock: &str, args: &[&str]) -> Output {
    common::run(&[(ADUBRU_MOCK, mock)], args)
}

fn states(v: &Value) -> Vec<String> {
    v["channels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["state"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn list_and_probe() {
    let o = run("5,9:2", &["list", "--json"]);
    assert!(o.status.success());
    let v = json_of(&o);
    let devs = v["devices"].as_array().unwrap();
    assert_eq!(devs.len(), 2);
    assert_eq!(devs[1]["model"], "ADUBRU9");
    assert_eq!(devs[1]["id"], 2);
    assert_eq!(devs[1]["pid"], "0x0084");
    assert_eq!(devs[1]["firmware"], "1.0.0");

    assert_eq!(run("5", &["probe", "-q"]).status.code(), Some(0));
    assert_eq!(run("", &["probe", "-q"]).status.code(), Some(1));
    assert_eq!(run("5", &["probe", "-q", "-d", "9"]).status.code(), Some(1));
}

#[test]
fn set_and_status() {
    let o = run("5", &["set", "1=on", "3=1", "--json"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(states(&json_of(&o)), ["on", "off", "on", "off", "off"]);

    let o = run("9", &["on", "all", "--json"]);
    assert_eq!(states(&json_of(&o)), vec!["on"; 9]);

    let o = run("5", &["set", "--bits", "01001", "--json"]);
    assert_eq!(states(&json_of(&o)), ["off", "on", "off", "off", "on"]);

    let o = run("5", &["status", "2", "4", "--json"]);
    let v = json_of(&o);
    assert_eq!(v["channels"].as_array().unwrap().len(), 2);
    assert_eq!(v["device"]["firmware"], "0.0.1");
}

#[test]
fn relay_alias_and_option_positions() {
    // 別名 relay、共通オプションと -d はどこに置いてもよい
    let o = run_top("5,9", &["relay", "-d", "9", "on", "2", "--json"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(json_of(&o)["device"]["model"], "ADUBRU9");
    let o = run_top("5,9", &["--json", "adubru", "status", "-d", "5"]);
    assert_eq!(json_of(&o)["device"]["model"], "ADUBRU5");
}

#[test]
fn human_output() {
    let o = run("5", &["on", "2"]);
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("ADUBRU5 #1 (fw 0.0.1)"), "{out}");
    assert!(out.contains("CH2 ON"), "{out}");
    assert!(out.contains("CH1 OFF"), "{out}");
    let o = run("5", &["on", "2", "-q"]);
    assert!(o.stdout.is_empty());
}

#[test]
fn errors_and_exit_codes() {
    // 範囲外のチャンネル
    let o = run("5", &["on", "6", "--json"]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(json_of(&o)["error"]["code"], "INVALID_ARGUMENT");
    // 未接続
    let o = run("", &["status", "--json"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(json_of(&o)["error"]["code"], "DEVICE_NOT_FOUND");
    // 複数台で指定なし
    let o = run("5,9", &["status"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("--device"));
    // --bits の桁数
    assert_eq!(
        run("5", &["set", "--bits", "101000000"]).status.code(),
        Some(2)
    );
    // pulse の上限
    assert_eq!(
        run("5", &["pulse", "1", "--ms", "120001"]).status.code(),
        Some(2)
    );
    // clear は存在しない
    assert_eq!(run("5", &["clear"]).status.code(), Some(2));
}

#[test]
fn device_selection() {
    let o = run("5,5:2,9", &["status", "-d", "5:2", "--json"]);
    assert!(o.status.success());
    assert_eq!(json_of(&o)["device"]["pid"], "0x007F");

    let o = command(&[(ADUBRU_MOCK, "5,9"), ("BTO_HARDWARE_ADUBRU_DEVICE", "9")])
        .args(["adubru", "status", "--json"])
        .output()
        .unwrap();
    assert_eq!(json_of(&o)["device"]["model"], "ADUBRU9");
}

#[test]
fn pulse_and_reset() {
    let o = run("5", &["pulse", "2", "--ms", "20", "--json"]);
    assert!(o.status.success());
    assert_eq!(states(&json_of(&o)), vec!["off"; 5]);
    let o = run("5", &["pulse", "1", "3", "--ms", "20", "--json"]);
    assert!(o.status.success());
    assert_eq!(states(&json_of(&o)), vec!["off"; 5]);
    let o = run("5", &["reset", "--json"]);
    assert_eq!(states(&json_of(&o)), vec!["off"; 5]);
}

#[test]
fn version() {
    let o = run("5", &["version", "--json"]);
    let v = json_of(&o);
    assert_eq!(v["cli"], env!("CARGO_PKG_VERSION"));
    assert_eq!(v["devices"][0]["firmware"], "0.0.1");
}

// ---------------------------------------------------------------------------
// MCP

/// ADUBRU だけを公開した MCP サーバー（stdio）
fn mcp(mock: &str, extra: &[&str]) -> Mcp {
    let mut args = vec!["--products", "adubru"];
    args.extend_from_slice(extra);
    Mcp::start(&[(ADUBRU_MOCK, mock)], &args)
}

#[test]
fn mcp_tools() {
    let mut m = mcp("5", &[]);
    assert_eq!(
        m.tool_names(),
        [
            "adubru_get_state",
            "adubru_pulse_relay",
            "adubru_reset",
            "adubru_set_relays",
            "list_devices"
        ]
    );

    let r = m.call(
        "adubru_set_relays",
        json!({"channels": [{"ch": 1, "state": "on"}, {"ch": 5, "state": "on"}]}),
    );
    assert_ne!(r["isError"], true, "{r}");
    assert_eq!(
        states(&r["structuredContent"]),
        ["on", "off", "off", "off", "on"]
    );

    // 状態はサーバープロセスの中で保たれる
    let r = m.call("adubru_get_state", json!({}));
    assert_eq!(
        states(&r["structuredContent"]),
        ["on", "off", "off", "off", "on"]
    );

    let r = m.call("adubru_pulse_relay", json!({"ch": 2, "ms": 10}));
    assert_eq!(r["structuredContent"]["channels"][1]["state"], "off");

    let r = m.call("adubru_reset", json!({}));
    assert_eq!(states(&r["structuredContent"]), vec!["off"; 5]);

    // 範囲外はツールのエラーとして返る
    let r = m.call(
        "adubru_set_relays",
        json!({"channels": [{"ch": 6, "state": "on"}]}),
    );
    assert_eq!(r["isError"], true);
    assert_eq!(r["structuredContent"]["error"]["code"], "INVALID_ARGUMENT");

    let r = m.call("adubru_pulse_relay", json!({"ch": 1, "ms": 120001}));
    assert_eq!(r["isError"], true);

    let r = m.call("list_devices", json!({}));
    assert_eq!(r["structuredContent"]["devices"][0]["model"], "ADUBRU5");
    assert_eq!(r["structuredContent"]["devices"][0]["product"], "adubru");
}

#[test]
fn mcp_pulse_channels_and_no_wait() {
    let mut m = mcp("5", &[]);
    let r = m.call("adubru_pulse_relay", json!({"channels": [1, 3], "ms": 10}));
    assert_eq!(states(&r["structuredContent"]), vec!["off"; 5]);

    // ch と channels はどちらか一方だけ
    let r = m.call(
        "adubru_pulse_relay",
        json!({"ch": 1, "channels": [3], "ms": 10}),
    );
    assert_eq!(r["isError"], true);
    let r = m.call("adubru_pulse_relay", json!({"ms": 10}));
    assert_eq!(r["isError"], true);
    let r = m.call(
        "adubru_pulse_relay",
        json!({"ch": 1, "ms": 0, "wait": false}),
    );
    assert_eq!(r["isError"], true);

    // wait: false はすぐに返り、裏で ON にして OFF に戻す
    let r = m.call(
        "adubru_pulse_relay",
        json!({"channels": [1, 3], "ms": 300, "wait": false}),
    );
    assert_eq!(r["structuredContent"]["started"], true, "{r}");
    sleep(Duration::from_millis(100));
    let r = m.call("adubru_get_state", json!({}));
    assert_eq!(
        states(&r["structuredContent"]),
        ["on", "off", "on", "off", "off"]
    );

    // OFF に戻る前に同じチャンネルへ次のパルスが来たら、そのチャンネルの OFF は次のパルスに合わせる
    m.call(
        "adubru_pulse_relay",
        json!({"ch": 1, "ms": 600, "wait": false}),
    );
    sleep(Duration::from_millis(400));
    let r = m.call("adubru_get_state", json!({}));
    assert_eq!(
        states(&r["structuredContent"]),
        ["on", "off", "off", "off", "off"]
    );
    sleep(Duration::from_millis(500));
    let r = m.call("adubru_get_state", json!({}));
    assert_eq!(states(&r["structuredContent"]), vec!["off"; 5]);
}

#[test]
fn mcp_read_only() {
    let mut m = mcp("5", &["--read-only"]);
    assert_eq!(m.tool_names(), ["adubru_get_state", "list_devices"]);
}

#[test]
fn mcp_allow_channels() {
    let mut m = mcp("5", &["--adubru-allow-channels", "1,2"]);
    let r = m.call(
        "adubru_set_relays",
        json!({"channels": [{"ch": 3, "state": "on"}]}),
    );
    assert_eq!(r["isError"], true);
    let r = m.call(
        "adubru_pulse_relay",
        json!({"channels": [1, 3], "ms": 10, "wait": false}),
    );
    assert_eq!(r["isError"], true);

    m.call(
        "adubru_set_relays",
        json!({"channels": [{"ch": 1, "state": "on"}]}),
    );
    let r = m.call("adubru_reset", json!({}));
    assert_eq!(states(&r["structuredContent"]), vec!["off"; 5]);
}

#[test]
fn mcp_device_argument() {
    let mut m = mcp("5,9:3", &[]);
    let r = m.call("adubru_get_state", json!({}));
    assert_eq!(r["structuredContent"]["error"]["code"], "AMBIGUOUS_DEVICE");
    let r = m.call("adubru_get_state", json!({"device": "9:3"}));
    assert_eq!(r["structuredContent"]["device"]["pid"], "0x0085");

    // --adubru-device で既定の基板を決められる
    let mut m = mcp("5,9:3", &["--adubru-device", "9:3"]);
    let r = m.call("adubru_get_state", json!({}));
    assert_eq!(r["structuredContent"]["device"]["pid"], "0x0085");
}

// ---------------------------------------------------------------------------
// MCP（Streamable HTTP）

fn http(mock: &str, extra: &[&str]) -> HttpMcp {
    let mut args = vec!["--products", "adubru"];
    args.extend_from_slice(extra);
    HttpMcp::start(&[(ADUBRU_MOCK, mock)], &args)
}

#[test]
fn mcp_http_requires_token() {
    // トークンなしでは起動しない
    let o = run_top("5", &["mcp", "--http", "127.0.0.1:0"]);
    assert_eq!(o.status.code(), Some(2));
    // 短いトークンも受け付けない
    let o = run_top("5", &["mcp", "--http", "127.0.0.1:0", "--token", "short"]);
    assert_eq!(o.status.code(), Some(2));
    // --no-auth は --http なしでは使えない
    let o = run_top("5", &["mcp", "--no-auth"]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn mcp_token_env_does_not_break_other_modes() {
    // BTO_HARDWARE_TOKEN が設定された環境でも、stdio の MCP サーバーはそのまま動く
    let mut m = Mcp::start(&[(ADUBRU_MOCK, "5"), ("BTO_HARDWARE_TOKEN", TOKEN)], &[]);
    assert!(m.tool_names().contains(&"adubru_get_state".to_string()));

    // --no-auth を付ければ、環境変数のトークンは使わない
    let m = HttpMcp::start(
        &[(ADUBRU_MOCK, "5"), ("BTO_HARDWARE_TOKEN", TOKEN)],
        &["--no-auth"],
    );
    assert_eq!(m.post("/mcp", &[], &initialize_body()).0, 200);
}

#[test]
fn mcp_http_auth() {
    let m = http("5", &["--token", TOKEN]);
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
        "5",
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
fn mcp_http_tools_share_state_across_requests() {
    let mut m = http("5", &["--token", TOKEN, "--adubru-allow-channels", "1,2"]);

    // --adubru-allow-channels は HTTP でも効く
    let r = m.call(
        "adubru_set_relays",
        json!({"channels": [{"ch": 3, "state": "on"}]}),
    );
    assert_eq!(r["isError"], true);

    // 1 リクエストごとに接続が変わっても、基板の状態と wait: false の予約は共有される
    m.call(
        "adubru_set_relays",
        json!({"channels": [{"ch": 2, "state": "on"}]}),
    );
    let r = m.call(
        "adubru_pulse_relay",
        json!({"ch": 1, "ms": 300, "wait": false}),
    );
    assert_eq!(r["structuredContent"]["started"], true, "{r}");
    sleep(Duration::from_millis(100));
    m.call(
        "adubru_pulse_relay",
        json!({"ch": 1, "ms": 600, "wait": false}),
    );
    sleep(Duration::from_millis(400));
    let r = m.call("adubru_get_state", json!({}));
    assert_eq!(
        states(&r["structuredContent"]),
        ["on", "on", "off", "off", "off"]
    );
    sleep(Duration::from_millis(500));
    let r = m.call("adubru_get_state", json!({}));
    assert_eq!(
        states(&r["structuredContent"]),
        ["off", "on", "off", "off", "off"]
    );
}
