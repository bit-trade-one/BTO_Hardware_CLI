//! MCP サーバーのうち ADUBRU の部分（ツール名は `adubru_` で始まる）。

use std::collections::HashMap;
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

use super::device::{Backend, Board, Selector};
use crate::error::Error;

type AppResult<T> = crate::error::Result<T>;
use super::ops::{self, State};
use crate::products::{BoxFuture, Listed, ProductServer};

pub struct Config {
    pub backend: Arc<dyn Backend>,
    pub selector: Option<Selector>,
    pub timeout: Duration,
    pub read_only: bool,
    pub allow_channels: Option<Vec<u8>>,
}

const WRITE_TOOLS: [&str; 3] = ["adubru_set_relays", "adubru_pulse_relay", "adubru_reset"];

const INSTRUCTIONS: &str = "\
ビット・トレード・ワン ADUBRU（USB 接続リレー制御基板）を操作します。\
ADUBRU5 は 5 チャンネル、ADUBRU9 は 9 チャンネルで、チャンネル番号は 1 始まりです。\
リレーの接点には AC100V などの負荷がつながっていることがあるので、操作の前に目的のチャンネルを確認してください。\
状態は基板の電源が切れるとすべて OFF に戻ります。\
基板が複数あるときは list_devices で調べ、device に \"5:2\"（機種:台番号）のように指定します。";

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeviceArg {
    /// 対象の基板。"5" / "9"（機種）、"5:2"（機種:台番号）、またはデバイスパス。1 台だけなら省略できる
    #[serde(default)]
    pub device: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ChannelState {
    /// チャンネル番号（1 始まり）
    pub ch: u8,
    /// on または off
    pub state: State,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetArgs {
    /// 対象の基板。"5" / "9"（機種）、"5:2"（機種:台番号）、またはデバイスパス。1 台だけなら省略できる
    #[serde(default)]
    pub device: Option<String>,
    /// 設定するチャンネルと状態の一覧。複数指定すると同時に切り替わる
    pub channels: Vec<ChannelState>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PulseArgs {
    /// 対象の基板。"5" / "9"（機種）、"5:2"（機種:台番号）、またはデバイスパス。1 台だけなら省略できる
    #[serde(default)]
    pub device: Option<String>,
    /// チャンネル番号（1 始まり）。ch と channels のどちらか一方を指定する
    #[serde(default)]
    pub ch: Option<u8>,
    /// 同時にパルスを出すチャンネル番号の一覧（1 始まり）。ch と channels のどちらか一方を指定する
    #[serde(default)]
    pub channels: Option<Vec<u8>>,
    /// ON にしておく時間（ミリ秒、1〜120000）
    pub ms: u64,
    /// 既定は true（OFF に戻るまで応答しない）。false にすると、すぐに応答を返し、ON にして ms 後に OFF に戻す操作を裏で行う。
    /// OFF に戻る前に同じチャンネルへ次の wait: false のパルスが来たら、OFF に戻す時刻をそちらに合わせて延ばす。
    /// 裏で起きた基板のエラーは応答に含まれない
    #[serde(default)]
    pub wait: Option<bool>,
}

/// wait: false のパルスが予約した OFF。チャンネルごとに最後の予約だけが OFF に戻す
#[derive(Default)]
struct PendingOff {
    next: u64,
    /// (デバイスパス, チャンネル) → 予約の番号
    latest: HashMap<(String, u8), u64>,
}

#[derive(Clone)]
pub struct RelayServer {
    cfg: Arc<Config>,
    /// 1 つの操作（pulse を含む）が終わるまで、次の操作を待たせる
    lock: Arc<Mutex<()>>,
    pending_off: Arc<Mutex<PendingOff>>,
    tool_router: ToolRouter<Self>,
}

fn tool_error(e: Error) -> CallToolResult {
    CallToolResult::structured_error(json!({"error": {"code": e.code(), "message": e.to_string()}}))
}

impl RelayServer {
    pub fn new(cfg: Config) -> Self {
        let mut tool_router = Self::tool_router();
        if cfg.read_only {
            for name in WRITE_TOOLS {
                tool_router.remove_route(name);
            }
        }
        RelayServer {
            cfg: Arc::new(cfg),
            lock: Arc::new(Mutex::new(())),
            pending_off: Arc::default(),
            tool_router,
        }
    }

    /// 基板を開いて `f` を実行し、最後に読み直した状態を返す。HID の処理はブロッキングなので別スレッドで行う。
    async fn with_board<F>(&self, device: Option<String>, f: F) -> Result<CallToolResult, ErrorData>
    where
        F: FnOnce(&mut Board, &Config) -> AppResult<()> + Send + 'static,
    {
        let cfg = self.cfg.clone();
        let lock = self.lock.clone();
        let res = tokio::task::spawn_blocking(move || -> AppResult<serde_json::Value> {
            let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
            let selector = match device.as_deref() {
                Some(d) => Some(Selector::parse(d)?),
                None => cfg.selector.clone(),
            };
            let mut board = ops::open_board(cfg.backend.as_ref(), selector.as_ref(), cfg.timeout)?;
            f(&mut board, &cfg)?;
            let snap = ops::snapshot(&mut board, &[])?;
            Ok(serde_json::to_value(snap).unwrap())
        })
        .await
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(match res {
            Ok(v) => CallToolResult::structured(v),
            Err(e) => tool_error(e),
        })
    }
}

/// ON にして OFF を予約し、`ms` 後に OFF に戻す。それまでに同じチャンネルへ次の予約が入ったら、そのチャンネルは次の予約に任せる。
async fn pulse_in_background(
    cfg: Arc<Config>,
    lock: Arc<Mutex<()>>,
    pending: Arc<Mutex<PendingOff>>,
    device: Option<String>,
    channels: Vec<u8>,
    ms: u64,
) {
    let (c, l, p) = (cfg.clone(), lock.clone(), pending.clone());
    let started = tokio::task::spawn_blocking(move || -> AppResult<(String, Vec<(u8, u64)>)> {
        let _guard = l.lock().unwrap_or_else(|p| p.into_inner());
        let selector = match device.as_deref() {
            Some(d) => Some(Selector::parse(d)?),
            None => c.selector.clone(),
        };
        let mut board = ops::open_board(c.backend.as_ref(), selector.as_ref(), c.timeout)?;
        let on: Vec<(u8, bool)> = channels.iter().map(|&ch| (ch, true)).collect();
        ops::set(&mut board, &on)?;
        let path = board.info.path.clone();
        let mut guard = p.lock().unwrap_or_else(|p| p.into_inner());
        let p = &mut *guard;
        let tickets = channels
            .iter()
            .map(|&ch| {
                p.next += 1;
                p.latest.insert((path.clone(), ch), p.next);
                (ch, p.next)
            })
            .collect();
        Ok((path, tickets))
    })
    .await;
    let (path, tickets) = match started {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return eprintln!("pulse_relay: {e}"),
        Err(e) => return eprintln!("pulse_relay: {e}"),
    };

    tokio::time::sleep(Duration::from_millis(ms)).await;

    let finished = tokio::task::spawn_blocking(move || -> AppResult<()> {
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        let off: Vec<(u8, bool)> = {
            let mut p = pending.lock().unwrap_or_else(|p| p.into_inner());
            tickets
                .iter()
                .filter(|&&(ch, t)| {
                    let key = (path.clone(), ch);
                    let mine = p.latest.get(&key) == Some(&t);
                    if mine {
                        p.latest.remove(&key);
                    }
                    mine
                })
                .map(|&(ch, _)| (ch, false))
                .collect()
        };
        if off.is_empty() {
            return Ok(());
        }
        let mut board = ops::open_board(
            cfg.backend.as_ref(),
            Some(&Selector::Path(path)),
            cfg.timeout,
        )?;
        ops::set(&mut board, &off)
    })
    .await;
    match finished {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("pulse_relay: {e}"),
        Err(e) => eprintln!("pulse_relay: {e}"),
    }
}

fn check_allowed(cfg: &Config, channels: &[u8]) -> AppResult<()> {
    if let Some(allowed) = &cfg.allow_channels
        && let Some(ch) = channels.iter().find(|c| !allowed.contains(c))
    {
        return Err(Error::InvalidArgument(format!(
            "チャンネル {ch} の操作は許可されていません（許可: {allowed:?}）"
        )));
    }
    Ok(())
}

#[tool_router]
impl RelayServer {
    /// 全チャンネルのリレーの状態を読む
    #[tool(
        name = "adubru_get_state",
        annotations(title = "ADUBRU: リレーの状態", read_only_hint = true)
    )]
    async fn get_state(
        &self,
        Parameters(a): Parameters<DeviceArg>,
    ) -> Result<CallToolResult, ErrorData> {
        self.with_board(a.device, |_, _| Ok(())).await
    }

    /// 指定したチャンネルを ON / OFF にし、読み直した全チャンネルの状態を返す
    #[tool(
        name = "adubru_set_relays",
        annotations(
            title = "ADUBRU: リレーの設定",
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true
        )
    )]
    async fn set_relays(
        &self,
        Parameters(a): Parameters<SetArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let changes: Vec<(u8, bool)> = a.channels.iter().map(|c| (c.ch, c.state.is_on())).collect();
        self.with_board(a.device, move |b, cfg| {
            let chs: Vec<u8> = changes.iter().map(|c| c.0).collect();
            check_allowed(cfg, &chs)?;
            ops::set(b, &changes)
        })
        .await
    }

    /// 指定したチャンネルを ms ミリ秒だけ ON にして OFF に戻す（元の状態にかかわらず OFF で終わる）。channels で複数のチャンネルを同時に切り替えられる。
    /// 既定では終わるまで応答しない。wait: false なら、すぐに応答を返して裏で行う
    #[tool(
        name = "adubru_pulse_relay",
        annotations(
            title = "ADUBRU: パルス出力",
            read_only_hint = false,
            destructive_hint = true
        )
    )]
    async fn pulse_relay(
        &self,
        Parameters(a): Parameters<PulseArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let chs = match (a.ch, a.channels) {
            (Some(ch), None) => vec![ch],
            (None, Some(chs)) if !chs.is_empty() => chs,
            _ => {
                return Ok(tool_error(Error::InvalidArgument(
                    "ch と channels のどちらか一方を指定してください".into(),
                )));
            }
        };
        if a.wait.unwrap_or(true) {
            return self
                .with_board(a.device, move |b, cfg| {
                    ops::check_pulse_ms(a.ms)?;
                    check_allowed(cfg, &chs)?;
                    ops::pulse(b, &chs, a.ms, &AtomicBool::new(false))
                })
                .await;
        }
        // 基板を開く前に返すので、ここで調べられる引数のエラーだけは応答で返す
        if let Err(e) = ops::check_pulse_ms(a.ms).and_then(|_| check_allowed(&self.cfg, &chs)) {
            return Ok(tool_error(e));
        }
        tokio::spawn(pulse_in_background(
            self.cfg.clone(),
            self.lock.clone(),
            self.pending_off.clone(),
            a.device,
            chs.clone(),
            a.ms,
        ));
        Ok(CallToolResult::structured(
            json!({"started": true, "channels": chs, "ms": a.ms}),
        ))
    }

    /// 全チャンネルを OFF（初期状態）にする。操作できるチャンネルが制限されているときは、そのチャンネルだけを OFF にする
    #[tool(
        name = "adubru_reset",
        annotations(
            title = "ADUBRU: 全 OFF",
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true
        )
    )]
    async fn reset(
        &self,
        Parameters(a): Parameters<DeviceArg>,
    ) -> Result<CallToolResult, ErrorData> {
        self.with_board(a.device, |b, cfg| {
            ops::reset(b, cfg.allow_channels.as_deref())
        })
        .await
    }
}

impl ProductServer for RelayServer {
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
