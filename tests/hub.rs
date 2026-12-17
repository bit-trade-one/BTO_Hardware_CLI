//! 複数の製品を 1 つのサーバー・1 つの実行ファイルで扱うことに関するテスト（両製品ともモック）。

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{
    ADIR01P_MOCK, ADUBRU_MOCK, HttpMcp, Mcp, SIGNALS, TOKEN, initialize_body, json_of, run,
};
use serde_json::{Value, json};

const BOTH: &[(&str, &str)] = &[(ADUBRU_MOCK, "5"), (ADIR01P_MOCK, "1")];

const ALL_TOOLS: [&str; 7] = [
    "adir01p_list_signals",
    "adir01p_send_signal",
    "adubru_get_state",
    "adubru_pulse_relay",
    "adubru_reset",
    "adubru_set_relays",
    "list_devices",
];

fn products(v: &Value) -> Vec<String> {
    v["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["product"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn cli_list_and_version_cover_all_products() {
    let o = run(
        &[(ADUBRU_MOCK, "5,9:2"), (ADIR01P_MOCK, "1")],
        &["list", "--json"],
    );
    assert!(o.status.success());
    let v = json_of(&o);
    assert_eq!(products(&v), ["adubru", "adubru", "adir01p"]);
    assert_eq!(v["devices"][2]["model"], "ADIR01P");

    let o = run(BOTH, &["list"]);
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("ADUBRU5 #1"), "{out}");
    assert!(out.contains("bto_hardware adubru -d 5:1"), "{out}");
    assert!(
        out.contains("bto_hardware adir01p -d mock://ADIR01P/1"),
        "{out}"
    );

    let v = json_of(&run(BOTH, &["version", "--json"]));
    assert_eq!(v["cli"], env!("CARGO_PKG_VERSION"));
    assert_eq!(products(&v), ["adubru", "adir01p"]);

    let o = run(&[(ADUBRU_MOCK, "")], &["list"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("接続されていません"));
}

#[test]
fn mock_of_one_product_never_falls_through_to_real_hardware() {
    // ADUBRU だけモックを指定したとき、ADIR01P は実機ではなく 0 台のモックになる。
    // 実機がつながっていない PC でも確かめられるよう、BTO_HARDWARE_DEBUG で HID 層に入っていないことを見る
    let envs = [(ADUBRU_MOCK, "9"), ("BTO_HARDWARE_DEBUG", "1")];
    let o = run(&envs, &["list", "--json"]);
    assert_eq!(products(&json_of(&o)), ["adubru"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("[debug] main"), "{err}");
    assert!(
        !err.contains("HidApi::new"),
        "実機の HID に触りました: {err}"
    );
    assert!(!err.contains("列挙（VID"), "実機の HID に触りました: {err}");

    let o = run(&envs, &["adir01p", "probe", "-q"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(!String::from_utf8_lossy(&o.stderr).contains("HidApi::new"));

    // 逆に ADIR01P だけモックでも、ADUBRU は実機に触らない
    let o = run(
        &[(ADIR01P_MOCK, "1"), ("BTO_HARDWARE_DEBUG", "1")],
        &["adubru", "list", "--json"],
    );
    assert!(json_of(&o)["devices"].as_array().unwrap().is_empty());
    assert!(!String::from_utf8_lossy(&o.stderr).contains("HidApi::new"));
}

#[test]
fn mcp_one_server_for_all_products() {
    let mut m = Mcp::start(BOTH, &["--adir01p-signals", SIGNALS]);
    assert_eq!(m.init["serverInfo"]["title"], "BTO Hardware MCP");
    let inst = m.init["instructions"].as_str().unwrap();
    assert!(inst.contains("ADUBRU"), "{inst}");
    assert!(inst.contains("ADIR01P"), "{inst}");
    assert!(inst.contains("adir01p_list_signals"), "{inst}");

    assert_eq!(m.tool_names(), ALL_TOOLS);

    // 共通の list_devices は全製品の行を product 付きで返す
    let r = m.call("list_devices", json!({}));
    assert_eq!(products(&r["structuredContent"]), ["adubru", "adir01p"]);
    let r = m.call("list_devices", json!({"product": "adir01p"}));
    assert_eq!(products(&r["structuredContent"]), ["adir01p"]);
    let r = m.call("list_devices", json!({"product": "relay"}));
    assert_eq!(products(&r["structuredContent"]), ["adubru"]);
    let r = m.call("list_devices", json!({"product": "nothing"}));
    assert_eq!(r["isError"], true);
    assert_eq!(r["structuredContent"]["error"]["code"], "INVALID_ARGUMENT");

    // 同じセッションで両方の製品を操作できる
    let r = m.call(
        "adubru_set_relays",
        json!({"channels": [{"ch": 2, "state": "on"}]}),
    );
    assert_eq!(r["structuredContent"]["channels"][1]["state"], "on", "{r}");
    let r = m.call("adir01p_send_signal", json!({"signal": "照明"}));
    assert_eq!(r["structuredContent"]["sent"][0]["slot"], 1, "{r}");

    // ない名前のツールはプロトコルのエラー
    let r = m.raw_request("tools/call", json!({"name": "nothing", "arguments": {}}));
    assert!(r.get("error").is_some(), "{r}");
}

#[test]
fn mcp_read_only_applies_to_every_product() {
    let mut m = Mcp::start(BOTH, &["--read-only"]);
    assert_eq!(
        m.tool_names(),
        ["adir01p_list_signals", "adubru_get_state", "list_devices"]
    );
    // 消したツールは呼べない
    let r = m.raw_request(
        "tools/call",
        json!({"name": "adubru_set_relays", "arguments": {"channels": []}}),
    );
    assert!(r.get("error").is_some(), "{r}");
}

#[test]
fn mcp_products_option_limits_tools() {
    let mut m = Mcp::start(BOTH, &["--products", "ir"]);
    assert_eq!(
        m.tool_names(),
        [
            "adir01p_list_signals",
            "adir01p_send_signal",
            "list_devices"
        ]
    );
    let r = m.call("list_devices", json!({}));
    assert_eq!(products(&r["structuredContent"]), ["adir01p"]);

    let o = run(BOTH, &["mcp", "--products", "nothing"]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn mcp_http_one_token_for_all_products() {
    let mut m = HttpMcp::start(BOTH, &["--token", TOKEN, "--adir01p-signals", SIGNALS]);
    let bearer = format!("Bearer {TOKEN}");
    // Bearer の /mcp でも、トークン付きの /mcp/<トークン> でも、両製品のツールを呼べる
    let r = m.request_at(
        "/mcp",
        &[("Authorization", &bearer)],
        "tools/call",
        json!({"name": "adubru_get_state", "arguments": {}}),
    );
    assert_eq!(r["structuredContent"]["device"]["model"], "ADUBRU5", "{r}");
    let r = m.request_at(
        "/mcp",
        &[("Authorization", &bearer)],
        "tools/call",
        json!({"name": "adir01p_send_signal", "arguments": {"signal": 5}}),
    );
    assert_eq!(r["structuredContent"]["sent"][0]["slot"], 5, "{r}");
    let r = m.call("adir01p_list_signals", json!({}));
    assert_eq!(r["structuredContent"]["signals"][0]["slot"], 1, "{r}");
    assert_eq!(m.tool_names(), ALL_TOOLS);

    // 違うトークンはどちらの製品にも通らない
    let init = initialize_body();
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
}

#[test]
fn mcp_locks_are_per_product() {
    let m = Arc::new(HttpMcp::start(
        BOTH,
        &["--token", TOKEN, "--adir01p-signals", SIGNALS],
    ));
    let path = format!("/mcp/{TOKEN}");
    let call = |m: &HttpMcp, name: &str, args: Value| -> Value {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": name, "arguments": args}});
        let (status, res) = m.post(&path, &[], &body.to_string());
        assert_eq!(status, 200, "{res}");
        serde_json::from_str(&res).unwrap()
    };

    // ADUBRU のパルス（終わるまで応答しない）の最中に、ADIR01P の送信は待たされない
    let m2 = m.clone();
    let p2 = path.clone();
    let pulse = std::thread::spawn(move || {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "adubru_pulse_relay", "arguments": {"ch": 1, "ms": 1500}}});
        m2.post(&p2, &[], &body.to_string())
    });
    std::thread::sleep(Duration::from_millis(200));

    let t = Instant::now();
    let r = call(&m, "adir01p_send_signal", json!({"signal": 3}));
    assert_eq!(
        r["result"]["structuredContent"]["sent"][0]["slot"], 3,
        "{r}"
    );
    assert!(
        t.elapsed() < Duration::from_millis(900),
        "ADIR01P の送信が ADUBRU のパルスに待たされました（{:?}）",
        t.elapsed()
    );

    // 同じ製品の中では、今までどおり 1 つずつ順に実行する
    let t = Instant::now();
    let r = call(&m, "adubru_get_state", json!({}));
    assert_eq!(
        r["result"]["structuredContent"]["channels"][0]["state"], "off",
        "{r}"
    );
    assert!(
        t.elapsed() >= Duration::from_millis(800),
        "ADUBRU の操作がパルスの途中に割り込みました（{:?}）",
        t.elapsed()
    );

    let (status, _) = pulse.join().unwrap();
    assert_eq!(status, 200);
}
