//! 製品ごとの実装と、その登録一覧。
//!
//! 製品を足すときは、`src/products/<id>/` に [`Product`] と [`ProductServer`] を実装し、
//! [`PRODUCTS`] に 1 行足す。CLI（`bto_hardware <id> ...`）、`bto_hardware list` / `version`、
//! MCP（ツールの一覧、`list_devices`、`mcp` の製品別フラグ）には、それだけで出るようになる。

pub mod adir01p;
pub mod adubru;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use clap::{ArgMatches, Command};
use rmcp::model::{CallToolRequestParams, CallToolResponse, Tool};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer};
use serde_json::Value;

use crate::error::Result;

/// 登録されている製品（CLI のヘルプやツールの一覧はこの順に並ぶ）
pub static PRODUCTS: &[&dyn Product] = &[&adubru::Adubru, &adir01p::Adir01p];

/// 製品の ID か別名から探す。
pub fn find(name: &str) -> Option<&'static dyn Product> {
    PRODUCTS
        .iter()
        .copied()
        .find(|p| p.id() == name || p.alias() == name)
}

/// 全製品で共通の CLI オプション
#[derive(Debug, Clone)]
pub struct Global {
    pub json: bool,
    pub quiet: bool,
    pub timeout: Duration,
}

/// 全製品で共通の MCP サーバーの設定
#[derive(Debug, Clone)]
pub struct McpGlobal {
    pub timeout: Duration,
    pub read_only: bool,
}

/// 接続中のデバイス 1 台分（`bto_hardware list` と MCP の `list_devices` 用）
#[derive(Debug, Clone)]
pub struct Listed {
    /// JSON の形（`"product"` を含む）
    pub json: Value,
    /// 人間向けの名前（`ADUBRU5 #1` など）
    pub label: String,
    /// 人間向けの補足（指定のしかた、デバイスパスなど）
    pub detail: String,
}

impl Listed {
    /// 製品の JSON に `"product": <id>` を足して作る。
    pub fn new(product: &str, mut json: Value, label: String, detail: String) -> Self {
        if let Value::Object(m) = &mut json {
            m.insert("product".into(), Value::from(product));
        }
        Listed {
            json,
            label,
            detail,
        }
    }

    pub fn firmware(&self) -> &str {
        self.json["firmware"].as_str().unwrap_or("?")
    }
}

/// 1 つの製品。
pub trait Product: Send + Sync + 'static {
    /// CLI のサブコマンド名で、MCP のツール名・フラグ・環境変数の接頭辞にもなる（例: `adubru`）
    fn id(&self) -> &'static str;
    /// CLI のサブコマンドの別名（例: `relay`）
    fn alias(&self) -> &'static str;
    /// 製品名（例: `ADUBRU（USB 接続リレー制御基板）`）
    fn title(&self) -> &'static str;

    /// `bto_hardware <id> ...` のサブコマンド
    fn cli_command(&self) -> Command;
    /// `bto_hardware <id> ...` を実行し、終了コードを返す。
    fn run_cli(&self, m: &ArgMatches, g: &Global) -> Result<i32>;

    /// `bto_hardware mcp` に、この製品のフラグ（`--<id>-...`）を足す。
    fn augment_mcp_args(&self, cmd: Command) -> Command;
    /// MCP サーバーのうち、この製品の部分を作る。
    fn mcp_server(&self, m: &ArgMatches, g: &McpGlobal) -> Result<Arc<dyn ProductServer>>;

    /// 接続中のデバイスをファームウェアのバージョン付きで列挙する（CLI 用）。
    fn list_devices(&self, timeout: Duration) -> Result<Vec<Listed>>;
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// MCP サーバーのうち 1 つの製品の部分。ハブ（[`crate::mcp::Hub`]）がツール名で振り分ける。
///
/// 操作の順番待ちのロックは製品ごとに持つ（ある製品の長い操作が、別の製品の操作を待たせないように）。
pub trait ProductServer: Send + Sync + 'static {
    fn id(&self) -> &'static str;
    fn title(&self) -> &'static str;
    /// MCP の instructions に入れる、この製品の説明
    fn instructions(&self) -> &'static str;
    /// 公開するツール（名前は `<id>_` で始める。`--read-only` なら書き込み系を除いたもの）
    fn tools(&self) -> Vec<Tool>;
    fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> BoxFuture<'_, std::result::Result<CallToolResponse, ErrorData>>;
    /// 接続中のデバイスの一覧（ブロッキング。この製品のロックを取って行う）
    fn list_devices(&self) -> Result<Vec<Listed>>;
}

/// モックを使うかどうか。どれか 1 つの製品でもモックの環境変数（`BTO_HARDWARE_<製品>_MOCK`）があれば、
/// 全製品をモックにする（指定のない製品は 0 台）。テスト中に実機のリレーなどが動かないようにするため。
pub fn mock_mode() -> bool {
    std::env::vars_os().any(|(k, _)| {
        k.to_str()
            .is_some_and(|k| k.starts_with("BTO_HARDWARE_") && k.ends_with("_MOCK"))
    })
}
