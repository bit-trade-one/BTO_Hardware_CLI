//! MCP サーバーの Streamable HTTP トランスポート。
//!
//! ngrok などで公開して、ChatGPT や Claude の Web 版から使うことを想定している。
//! エンドポイントは 2 つで、どちらも同じ MCP サーバー（全製品のツールを持つハブ）につながる。
//! 認証のトークンはサーバー全体で 1 つ。
//!
//! - `/mcp`: `Authorization: Bearer <トークン>` で認証する（ヘッダーを設定できるクライアント向け）
//! - `/mcp/<トークン>`: URL だけで認証する（ChatGPT のように、ヘッダーを設定できないクライアント向け）
//!
//! それ以外のパスは 404 を返す（`/.well-known/oauth-*` も 404 なので、クライアントは OAuth を求められたと誤解しない）。

use std::io::Write;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};

use crate::error::{Error, Result};
use crate::mcp::Hub;

/// トークンに使える最短の長さ
pub const MIN_TOKEN_LEN: usize = 16;

pub struct HttpConfig {
    /// 待ち受けるアドレス（`127.0.0.1:8080` など）
    pub addr: String,
    /// None なら認証しない
    pub token: Option<String>,
    /// loopback のほかに受け付ける Host ヘッダー。`*` を含むと Host を調べない
    pub allowed_hosts: Vec<String>,
}

/// トークンの長さと文字種を調べる。URL のパスにも入れるので、URL でそのまま使える文字に限る。
pub fn check_token(token: &str) -> Result<()> {
    if token.len() < MIN_TOKEN_LEN {
        return Err(Error::InvalidArgument(format!(
            "トークンは {MIN_TOKEN_LEN} 文字以上にしてください"
        )));
    }
    if !token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
    {
        return Err(Error::InvalidArgument(
            "トークンに使えるのは英数字と - . _ ~ だけです".into(),
        ));
    }
    Ok(())
}

/// 長さ以外の情報がもれないように、内容によらず同じ手間で比べる
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// 断るリクエストの本文を読み捨てる（念のため。未読のデータを残して閉じると、OS によっては
/// 接続がリセットされて応答が届かないおそれがある）。認証前なので読む量には上限を設ける
async fn drain(req: Request) {
    let _ = axum::body::to_bytes(req.into_body(), 64 * 1024).await;
}

async fn auth(State(token): State<Arc<str>>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let ok = match path.strip_prefix("/mcp/") {
        // パスのトークンが違うときは、エンドポイントがないのと同じ扱いにする
        Some(t) if !same(t.as_bytes(), token.as_bytes()) => {
            drain(req).await;
            return StatusCode::NOT_FOUND.into_response();
        }
        Some(_) => true,
        None => req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().split_once(' '))
            .is_some_and(|(scheme, t)| {
                scheme.eq_ignore_ascii_case("bearer") && same(t.trim().as_bytes(), token.as_bytes())
            }),
    };
    if ok {
        next.run(req).await
    } else {
        drain(req).await;
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            "Unauthorized",
        )
            .into_response()
    }
}

pub async fn serve(server: Hub, cfg: HttpConfig) -> Result<()> {
    let mut hosts = vec!["localhost".to_string(), "127.0.0.1".into(), "::1".into()];
    hosts.extend(cfg.allowed_hosts.iter().cloned());
    let mut http_cfg = StreamableHttpServerConfig::default()
        // サーバーから通知を送らないので、セッションを持たずに 1 回の POST に JSON で答える。
        // プロキシ越しでも扱いやすく、サーバーを再起動してもクライアントはそのまま使い続けられる
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_allowed_hosts(hosts);
    if cfg.allowed_hosts.iter().any(|h| h == "*") {
        http_cfg = http_cfg.disable_allowed_hosts();
    }

    // すべての接続で 1 つの Hub を共有する（製品ごとの順番待ちと、ADUBRU の wait: false の予約を接続をまたいで効かせるため）
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(NeverSessionManager::default()),
        http_cfg,
    );

    let mut app = Router::new()
        .route_service("/mcp", service.clone())
        .route_service("/mcp/{token}", service);
    if let Some(token) = &cfg.token {
        app = app.route_layer(middleware::from_fn_with_state(
            Arc::<str>::from(token.as_str()),
            auth,
        ));
    }

    let addr = if !cfg.addr.is_empty() && cfg.addr.bytes().all(|b| b.is_ascii_digit()) {
        format!("127.0.0.1:{}", cfg.addr)
    } else {
        cfg.addr.clone()
    };
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| Error::Communication(format!("{addr} で待ち受けられません: {e}")))?;
    let local = listener
        .local_addr()
        .map_err(|e| Error::Communication(e.to_string()))?;
    // トークンは画面やログに残さない。stderr が閉じられていても止まらないように、書けなくても無視する
    let auth = if cfg.token.is_some() {
        "Authorization: Bearer <トークン> を付けて /mcp に送るか、/mcp/<トークン> に送ってください"
    } else {
        "なし（--no-auth）"
    };
    let _ = writeln!(
        std::io::stderr(),
        "MCP サーバー（Streamable HTTP）: http://{local}/mcp で待ち受けています\n  認証: {auth}"
    );

    axum::serve(listener, app)
        .await
        .map_err(|e| Error::Communication(format!("MCP サーバーが異常終了しました: {e}")))
}
