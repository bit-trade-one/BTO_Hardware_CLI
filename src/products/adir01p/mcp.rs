//! MCP サーバーのうち ADIR01P の部分（ツール名は `adir01p_` で始まる）。

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolRequestParams, CallToolResponse, CallToolResult, Tool};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use super::device::Backend;
use super::ops;
use super::signals::{self, Signal};
use crate::error::Error;
use crate::products::{BoxFuture, Listed, ProductServer};

type AppResult<T> = crate::error::Result<T>;

pub struct Config {
    pub backend: Arc<dyn Backend>,
    pub device: Option<String>,
    pub signals: Option<PathBuf>,
    pub timeout: Duration,
    pub read_only: bool,
    pub allow_signals: Option<Vec<String>>,
}

const WRITE_TOOLS: [&str; 1] = ["adir01p_send_signal"];

const INSTRUCTIONS: &str = "\
ビット・トレード・ワン ADIR01P（USB赤外線リモコンアドバンス）から、記憶したリモコン信号を赤外線で送信します。\
信号はメーカーの送信設定アプリで記憶させたもので、記憶番号（1〜32）かアプリで付けた名前で指定します。\
送信できる信号は adir01p_list_signals で調べてください。\
電源ボタンのように、送るたびに状態が切り替わる信号があるので、同じ信号を続けて送るときは目的の回数を確かめてください。";

/// 記憶番号（数）または名前（文字列）
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum SignalKey {
    Slot(u32),
    Name(String),
}

impl SignalKey {
    fn as_key(&self) -> String {
        match self {
            SignalKey::Slot(n) => n.to_string(),
            SignalKey::Name(s) => s.clone(),
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SendArgs {
    /// 送信する信号。記憶番号（1〜32）またはアプリで付けた名前（adir01p_list_signals の name）
    pub signal: SignalKey,
    /// 繰り返す回数（1〜20、既定 1）
    #[serde(default)]
    pub repeat: Option<u32>,
    /// 繰り返すときの送信の間隔（ミリ秒、0〜10000、既定 100）
    #[serde(default)]
    pub gap_ms: Option<u64>,
    /// 対象の基板のデバイスパス（list_devices の path）。1 台だけなら省略できる
    #[serde(default)]
    pub device: Option<String>,
}

#[derive(Clone)]
pub struct IrServer {
    cfg: Arc<Config>,
    /// 1 つの操作が終わるまで、次の操作を待たせる
    lock: Arc<Mutex<()>>,
    tool_router: ToolRouter<Self>,
}

fn tool_error(e: Error) -> CallToolResult {
    CallToolResult::structured_error(json!({"error": {"code": e.code(), "message": e.to_string()}}))
}

/// `--allow-signals` で送信が許されている信号か。指定は記憶番号か名前。
fn is_allowed(cfg: &Config, s: &Signal) -> bool {
    match &cfg.allow_signals {
        None => true,
        Some(list) => list.iter().map(|a| a.trim()).any(|a| {
            if !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit()) {
                a.parse::<u8>().ok() == Some(s.slot)
            } else {
                a == s.name
            }
        }),
    }
}

impl IrServer {
    pub fn new(cfg: Config) -> Self {
        let mut tool_router = Self::tool_router();
        if cfg.read_only {
            for name in WRITE_TOOLS {
                tool_router.remove_route(name);
            }
        }
        IrServer {
            cfg: Arc::new(cfg),
            lock: Arc::new(Mutex::new(())),
            tool_router,
        }
    }

    /// ブロッキングする処理を順番待ちのロックを取って別スレッドで行い、結果をツールの結果にする。
    async fn run<F>(&self, f: F) -> Result<CallToolResult, ErrorData>
    where
        F: FnOnce(&Config) -> AppResult<serde_json::Value> + Send + 'static,
    {
        let cfg = self.cfg.clone();
        let lock = self.lock.clone();
        let res = tokio::task::spawn_blocking(move || {
            let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
            f(&cfg)
        })
        .await
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(match res {
            Ok(v) => CallToolResult::structured(v),
            Err(e) => tool_error(e),
        })
    }
}

#[tool_router]
impl IrServer {
    /// 送信できるリモコン信号の一覧（記憶番号、名前、周波数、長さ）。信号ファイルは呼ぶたびに読み直す
    #[tool(
        name = "adir01p_list_signals",
        annotations(title = "ADIR01P: 記憶した信号の一覧", read_only_hint = true)
    )]
    async fn list_signals(&self) -> Result<CallToolResult, ErrorData> {
        self.run(|cfg| {
            let all = ops::load_signals(cfg.signals.as_deref())?;
            let list: Vec<serde_json::Value> = all
                .iter()
                .map(|s| {
                    let mut v = serde_json::to_value(s.summary()).unwrap();
                    if cfg.allow_signals.is_some() {
                        v["allowed"] = json!(is_allowed(cfg, s));
                    }
                    v
                })
                .collect();
            Ok(json!({
                "file": cfg.signals.as_deref().unwrap().display().to_string(),
                "signals": list
            }))
        })
        .await
    }

    /// 記憶したリモコン信号を赤外線で送信する。送信が終わってから応答する。
    /// 電源ボタンなどは送るたびに切り替わるので、repeat を付けるときは回数に注意する
    #[tool(
        name = "adir01p_send_signal",
        annotations(
            title = "ADIR01P: 信号の送信",
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false
        )
    )]
    async fn send_signal(
        &self,
        Parameters(a): Parameters<SendArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |cfg| {
            let repeat = a.repeat.unwrap_or(1);
            let gap = a.gap_ms.unwrap_or(ops::GAP_DEFAULT_MS);
            ops::check_repeat(repeat)?;
            ops::check_gap(gap)?;
            let all = ops::load_signals(cfg.signals.as_deref())?;
            let sig = signals::find(&all, &a.signal.as_key())?.clone();
            if !is_allowed(cfg, &sig) {
                return Err(Error::InvalidArgument(format!(
                    "信号「{} {}」の送信は許可されていません（--allow-signals）",
                    sig.slot,
                    signals::display_name(&sig.name)
                )));
            }
            let device = a.device.or_else(|| cfg.device.clone());
            let mut board = ops::open_board(cfg.backend.as_ref(), device.as_deref(), cfg.timeout)?;
            let report = ops::send_many(
                &mut board,
                std::slice::from_ref(&sig),
                repeat,
                Duration::from_millis(gap),
                &AtomicBool::new(false),
            )?;
            Ok(serde_json::to_value(report).unwrap())
        })
        .await
    }
}

impl ProductServer for IrServer {
    fn id(&self) -> &'static str {
        super::ID
    }

    fn title(&self) -> &'static str {
        super::TITLE
    }

    fn instructions(&self) -> &'static str {
        INSTRUCTIONS
    }

    fn tools(&self) -> Vec<Tool> {
        self.tool_router.list_all()
    }

    fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> BoxFuture<'_, Result<CallToolResponse, ErrorData>> {
        Box::pin(async move {
            let tcc = ToolCallContext::new(self, request, context);
            self.tool_router.call(tcc).await
        })
    }

    fn list_devices(&self) -> AppResult<Vec<Listed>> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let devs = ops::list(self.cfg.backend.as_ref(), self.cfg.timeout)?;
        Ok(devs.iter().map(super::listed).collect())
    }
}
