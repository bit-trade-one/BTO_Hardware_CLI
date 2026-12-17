//! MCP サーバー（BTO Hardware MCP）。stdio と Streamable HTTP の両方で、1 つのサーバーが全製品を扱う。
//!
//! rmcp の `ToolRouter<S>` はサーバーの型ごとに分かれていて、別の型のルーターとはまとめられない。
//! そこで、各製品は自分のサーバー型と `#[tool_router]` を持ち（[`ProductServer`]）、
//! この [`Hub`] がツール名で振り分ける。ハブ自身のツールは、全製品共通の `list_devices` だけ。

pub mod http;

use std::collections::HashMap;
use std::sync::Arc;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, Implementation,
    ListToolsResult, PaginatedRequestParams, ProtocolVersion, ResultType, ServerCapabilities,
    ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use crate::error::Error;
use crate::products::ProductServer;

type AppResult<T> = crate::error::Result<T>;

pub const SERVER_NAME: &str = "bto_hardware";
pub const SERVER_TITLE: &str = "BTO Hardware MCP";

const INSTRUCTIONS_HEAD: &str = "\
ビット・トレード・ワン（Bit Trade One）の USB 機器を操作する MCP サーバー（BTO Hardware MCP）です。\
ツール名の接頭辞が製品を表します。接続中の機器は list_devices で調べられます（product で製品を絞り込めます）。";

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListArgs {
    /// 製品で絞り込む（例: "adubru"、"adir01p"。別名 "relay"、"ir" も使える）。省略すると全製品
    #[serde(default)]
    pub product: Option<String>,
}

#[derive(Clone)]
pub struct Hub {
    products: Arc<Vec<Arc<dyn ProductServer>>>,
    /// 製品のツール名 → `products` の添字
    by_tool: Arc<HashMap<String, usize>>,
    /// ハブ自身のツールと全製品のツール（`tools/list` の順）
    tools: Arc<Vec<Tool>>,
    instructions: Arc<str>,
    tool_router: ToolRouter<Hub>,
}

fn tool_error(e: Error) -> CallToolResult {
    CallToolResult::structured_error(e.to_json())
}

impl Hub {
    pub fn new(products: Vec<Arc<dyn ProductServer>>) -> Self {
        let tool_router = Self::tool_router();
        let mut tools = tool_router.list_all();
        let mut by_tool = HashMap::new();
        let mut instructions = INSTRUCTIONS_HEAD.to_string();
        for (i, p) in products.iter().enumerate() {
            for t in p.tools() {
                let name = t.name.to_string();
                assert!(
                    name.starts_with(&format!("{}_", p.id())),
                    "製品 {} のツール名 {name} に接頭辞がありません",
                    p.id()
                );
                assert!(
                    !tool_router.has_route(&name) && by_tool.insert(name.clone(), i).is_none(),
                    "ツール名 {name} が重複しています"
                );
                tools.push(t);
            }
            instructions.push_str(&format!(
                "\n\n## {}（ツール名は {}_ で始まる）\n{}",
                p.title(),
                p.id(),
                p.instructions()
            ));
        }
        Hub {
            products: Arc::new(products),
            by_tool: Arc::new(by_tool),
            tools: Arc::new(tools),
            instructions: Arc::from(instructions),
            tool_router,
        }
    }
}

#[tool_router]
impl Hub {
    /// 接続中の機器を全製品について列挙する（製品、機種、デバイスパス、ファームウェアバージョンなど）。
    /// 各行の product が製品を表し、その製品のツールは product_ で始まる名前になっている。
    /// product を省略すると全製品を順に調べるので、どれかの製品の操作（長いパルスなど）が終わるまで待たされる
    #[tool(annotations(title = "接続中の機器の一覧", read_only_hint = true))]
    async fn list_devices(
        &self,
        Parameters(a): Parameters<ListArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        // 別名（relay / ir）は製品 ID に読み替える。CLI の --products と同じ
        let want = a
            .product
            .as_deref()
            .map(|name| crate::products::find(name).map_or(name, |p| p.id()));
        let selected: Vec<Arc<dyn ProductServer>> = self
            .products
            .iter()
            .filter(|p| want.is_none_or(|id| p.id() == id))
            .cloned()
            .collect();
        if let Some(id) = &a.product
            && selected.is_empty()
        {
            let ids: Vec<&str> = self.products.iter().map(|p| p.id()).collect();
            return Ok(tool_error(Error::InvalidArgument(format!(
                "製品 {id} はありません（このサーバーの製品: {}）",
                ids.join(", ")
            ))));
        }
        let mut devices = Vec::new();
        // 製品ごとにロックを取って順に調べる（HID の処理はブロッキングなので別スレッドで行う）
        for p in selected {
            let res: AppResult<_> = tokio::task::spawn_blocking(move || p.list_devices())
                .await
                .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
            match res {
                Ok(list) => devices.extend(list.into_iter().map(|l| l.json)),
                Err(e) => return Ok(tool_error(e)),
            }
        }
        Ok(CallToolResult::structured(json!({ "devices": devices })))
    }
}

impl ServerHandler for Hub {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(
                Implementation::new(SERVER_NAME, env!("CARGO_PKG_VERSION"))
                    .with_title(SERVER_TITLE),
            )
            .with_instructions(self.instructions.to_string())
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        // #[tool_handler] が生成するものと同じ形にする
        let supports_cache_hints = context
            .protocol_version()
            .is_some_and(|version| version >= ProtocolVersion::V_2026_07_28);
        Ok(ListToolsResult {
            result_type: Some(ResultType::COMPLETE),
            tools: self.tools.as_ref().clone(),
            meta: None,
            next_cursor: None,
            ttl_ms: supports_cache_hints.then_some(0),
            cache_scope: supports_cache_hints.then_some(CacheScope::Public),
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if self.tool_router.has_route(&request.name) {
            let tcc = ToolCallContext::new(self, request, context);
            return self.tool_router.call(tcc).await;
        }
        match self.by_tool.get(request.name.as_ref()) {
            Some(&i) => self.products[i].call_tool(request, context).await,
            None => Err(ErrorData::invalid_params("tool not found", None)),
        }
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tools.iter().find(|t| t.name == name).cloned()
    }
}

/// MCP サーバーのつなぎ方
pub enum Transport {
    Stdio,
    Http(http::HttpConfig),
}

pub fn serve(hub: Hub, transport: Transport) -> AppResult<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| Error::Communication(format!("ランタイムを起動できません: {e}")))?;
    rt.block_on(async {
        match transport {
            Transport::Http(cfg) => http::serve(hub, cfg).await,
            Transport::Stdio => {
                let service = hub.serve(rmcp::transport::stdio()).await.map_err(|e| {
                    Error::Communication(format!("MCP サーバーを起動できません: {e}"))
                })?;
                service.waiting().await.map_err(|e| {
                    Error::Communication(format!("MCP サーバーが異常終了しました: {e}"))
                })?;
                Ok(())
            }
        }
    })
}
