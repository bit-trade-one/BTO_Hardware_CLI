//! トップレベルの CLI。`list` / `version` / `mcp` は全製品共通で、製品の操作は `bto_hardware <製品> ...`。
//!
//! 製品のサブコマンドと `mcp` の製品別フラグは、[`crate::products::PRODUCTS`] から組み立てる
//! （製品を足しても、このファイルは直さなくてよい）。

use std::sync::Arc;
use std::time::Duration;

use clap::builder::{PossibleValue, PossibleValuesParser};
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use serde_json::json;

use crate::error::{Error, Result};
use crate::mcp::{self, Hub, http};
use crate::products::{self, Global, Listed, McpGlobal, PRODUCTS, Product, ProductServer};

/// HTTP の認証トークンの環境変数（全製品で 1 つ）
pub const TOKEN_ENV: &str = "BTO_HARDWARE_TOKEN";

const AFTER_HELP: &str = "\
製品ごとの操作は `bto_hardware <製品> --help` を参照してください。

終了コード:
  0  成功
  1  対象の機器が見つからない
  2  引数エラー（範囲外の指定、対象の機器があいまい、など）
  3  機器がコマンドを受け付けなかった
  4  通信エラー（タイムアウト、デバイスを開けない、など）
  130  Ctrl+C で中断された";

pub fn command() -> Command {
    let mut help = String::from("製品:");
    for p in PRODUCTS {
        help.push_str(&format!(
            "\n  {:<8} 別名 {:<6} {}",
            p.id(),
            p.alias(),
            p.title()
        ));
    }
    help.push_str("\n\n");
    help.push_str(AFTER_HELP);
    let mut cmd = Command::new("bto_hardware")
        .version(env!("CARGO_PKG_VERSION"))
        .about("BTO Hardware MCP: ビット・トレード・ワンの USB 機器を、コマンドラインと AI エージェント（MCP）から操作します")
        .after_help(help)
        .subcommand_required(true)
        .arg_required_else_help(true)
        .arg(
            Arg::new("json")
                .long("json")
                .global(true)
                .action(ArgAction::SetTrue)
                .help("結果を JSON で出力する"),
        )
        .arg(
            Arg::new("timeout")
                .long("timeout")
                .global(true)
                .value_name("MS")
                .value_parser(value_parser!(u64))
                .default_value("1000")
                .help("応答のタイムアウト（ミリ秒）"),
        )
        .arg(
            Arg::new("quiet")
                .short('q')
                .long("quiet")
                .global(true)
                .action(ArgAction::SetTrue)
                .help("成功したときは何も出力しない"),
        )
        .subcommand(Command::new("list").about("接続中の機器を全製品について表示する"))
        .subcommand(
            Command::new("version").about("このツールと、接続中の全機器のファームウェアのバージョンを表示する"),
        )
        .subcommand(mcp_command());
    for p in PRODUCTS {
        cmd = cmd.subcommand(p.cli_command());
    }
    cmd
}

fn mcp_command() -> Command {
    let names: Vec<PossibleValue> = PRODUCTS
        .iter()
        .map(|p| PossibleValue::new(p.id()).alias(p.alias()))
        .collect();
    let mut cmd = Command::new("mcp")
        .about("MCP サーバーとして起動する（既定は stdio。--http で Streamable HTTP）。全製品のツールを 1 つのサーバーで公開する")
        .arg(
            Arg::new("read_only")
                .long("read-only")
                .action(ArgAction::SetTrue)
                .help("全製品で、読み取り系のツールだけを公開する"),
        )
        .arg(
            Arg::new("products")
                .long("products")
                .value_name("PRODUCT,...")
                .value_delimiter(',')
                .value_parser(PossibleValuesParser::new(names))
                .help("公開する製品を限る（省略すると全製品）"),
        )
        .arg(
            Arg::new("http")
                .long("http")
                .value_name("ADDR")
                .help("Streamable HTTP で待ち受ける（例: 8080 / 127.0.0.1:8080。ポートだけなら 127.0.0.1）。エンドポイントは /mcp（Bearer 認証）と /mcp/<トークン>"),
        )
        .arg(
            // 環境変数から来た値にも requires が効くので、--http との組み合わせは run_mcp で調べる
            Arg::new("token")
                .long("token")
                .env(TOKEN_ENV)
                .hide_env_values(true)
                .value_name("TOKEN")
                .help("HTTP の認証に使うトークン（16 文字以上、英数字と - . _ ~）。全製品で共通。stdio では使わない"),
        )
        .arg(
            Arg::new("no_auth")
                .long("no-auth")
                .action(ArgAction::SetTrue)
                .requires("http")
                .help("HTTP で認証しない（トークンが指定されていても使わない。インターネットに公開するときは使わないこと）"),
        )
        .arg(
            Arg::new("allowed_host")
                .long("allowed-host")
                .value_name("HOST,...")
                .value_delimiter(',')
                .action(ArgAction::Append)
                .requires("http")
                .help("loopback のほかに受け付ける Host ヘッダー（例: xxxx.ngrok-free.dev）。* なら Host を調べない"),
        );
    for p in PRODUCTS {
        cmd = p.augment_mcp_args(cmd);
    }
    cmd
}

/// 終了コードを返す。
pub fn run(m: ArgMatches) -> i32 {
    let g = Global {
        json: m.get_flag("json"),
        quiet: m.get_flag("quiet"),
        timeout: Duration::from_millis(*m.get_one::<u64>("timeout").unwrap_or(&1000)),
    };
    match run_inner(&m, &g) {
        Ok(code) => code,
        Err(e) => {
            if g.json {
                println!("{}", e.to_json());
            } else {
                eprintln!("エラー: {e}");
            }
            e.exit_code()
        }
    }
}

fn run_inner(m: &ArgMatches, g: &Global) -> Result<i32> {
    match m.subcommand() {
        Some(("list", _)) => list(g),
        Some(("version", _)) => version(g),
        Some(("mcp", sm)) => run_mcp(sm, g),
        Some((name, sm)) => match products::find(name) {
            Some(p) => p.run_cli(sm, g),
            None => Err(Error::InvalidArgument(format!(
                "不明なサブコマンドです: {name}"
            ))),
        },
        None => Err(Error::InvalidArgument(
            "サブコマンドを指定してください".into(),
        )),
    }
}

/// 全製品の接続中の機器
fn list_all(g: &Global) -> Result<Vec<Listed>> {
    let mut out = Vec::new();
    for p in PRODUCTS {
        out.extend(p.list_devices(g.timeout)?);
    }
    Ok(out)
}

fn list(g: &Global) -> Result<i32> {
    let devs = list_all(g)?;
    if g.json {
        let v: Vec<_> = devs.iter().map(|d| &d.json).collect();
        println!("{}", json!({ "devices": v }));
    } else if g.quiet {
    } else if devs.is_empty() {
        println!("ビット・トレード・ワンの機器は接続されていません");
    } else {
        for d in &devs {
            println!("{:<11} fw={:<6} {}", d.label, d.firmware(), d.detail);
        }
    }
    Ok(0)
}

fn version(g: &Global) -> Result<i32> {
    let devs = list_all(g)?;
    if g.json {
        let v: Vec<_> = devs.iter().map(|d| &d.json).collect();
        println!(
            "{}",
            json!({ "cli": env!("CARGO_PKG_VERSION"), "devices": v })
        );
    } else if !g.quiet {
        println!("bto_hardware {}", env!("CARGO_PKG_VERSION"));
        for d in &devs {
            println!("{} fw {}", d.label, d.firmware());
        }
    }
    Ok(0)
}

fn run_mcp(m: &ArgMatches, g: &Global) -> Result<i32> {
    let transport = match m.get_one::<String>("http") {
        None => mcp::Transport::Stdio,
        Some(addr) => {
            let no_auth = m.get_flag("no_auth");
            let token = if no_auth {
                None
            } else {
                m.get_one::<String>("token").cloned()
            };
            match &token {
                Some(t) => http::check_token(t)?,
                None if !no_auth => {
                    return Err(Error::InvalidArgument(format!(
                        "--http では --token（または環境変数 {TOKEN_ENV}）で認証のトークンを指定してください。\
                         認証なしで動かすときは --no-auth を付けます"
                    )));
                }
                None => {}
            }
            mcp::Transport::Http(http::HttpConfig {
                addr: addr.clone(),
                token,
                allowed_hosts: m
                    .get_many::<String>("allowed_host")
                    .map(|v| v.cloned().collect())
                    .unwrap_or_default(),
            })
        }
    };

    let selected: Vec<&'static dyn Product> = match m.get_many::<String>("products") {
        None => PRODUCTS.to_vec(),
        Some(names) => {
            let names: Vec<&'static dyn Product> =
                names.filter_map(|n| products::find(n)).collect();
            PRODUCTS
                .iter()
                .copied()
                .filter(|p| names.iter().any(|n| n.id() == p.id()))
                .collect()
        }
    };
    let mg = McpGlobal {
        timeout: g.timeout,
        read_only: m.get_flag("read_only"),
    };
    let servers = selected
        .iter()
        .map(|p| p.mcp_server(m, &mg))
        .collect::<Result<Vec<Arc<dyn ProductServer>>>>()?;
    mcp::serve(Hub::new(servers), transport)?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clap_definition_is_valid() {
        command().debug_assert();
    }

    #[test]
    fn product_ids_are_unique_and_usable_as_prefixes() {
        let mut seen = Vec::new();
        for p in PRODUCTS {
            for name in [p.id(), p.alias()] {
                assert!(!seen.contains(&name), "{name} が重複しています");
                assert!(
                    !["list", "version", "mcp", "help"].contains(&name),
                    "{name} は共通のサブコマンドと重なります"
                );
                seen.push(name);
            }
            assert!(
                p.id()
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
                "製品 ID {} は小文字の英数字にしてください",
                p.id()
            );
        }
    }

    #[test]
    fn parses_product_subcommands_and_globals() {
        let m = command()
            .try_get_matches_from(["bto_hardware", "relay", "on", "1", "--json", "-d", "5:2"])
            .unwrap();
        assert!(m.get_flag("json"));
        let (name, _) = m.subcommand().unwrap();
        assert_eq!(products::find(name).unwrap().id(), "adubru");
    }

    #[test]
    fn mcp_has_prefixed_product_flags() {
        let m = command()
            .try_get_matches_from([
                "bto_hardware",
                "mcp",
                "--adubru-allow-channels",
                "1,2",
                "--adir01p-allow-signals",
                "1,照明",
                "--products",
                "relay,adir01p",
            ])
            .unwrap();
        let (_, sm) = m.subcommand().unwrap();
        let p: Vec<&String> = sm.get_many::<String>("products").unwrap().collect();
        assert_eq!(p, ["relay", "adir01p"]);
    }
}
