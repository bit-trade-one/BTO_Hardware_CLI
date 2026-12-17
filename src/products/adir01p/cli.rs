use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::{Parser, Subcommand};
use serde_json::json;

use super::device::{Backend, Board};
use super::ops;
use super::signals;
use crate::error::{Error, Result};
use crate::products::Global;

/// `--device` の環境変数（CLI と MCP の `--adir01p-device` で共通）
pub const DEVICE_ENV: &str = "BTO_HARDWARE_ADIR01P_DEVICE";
/// `--signals` の環境変数（CLI と MCP の `--adir01p-signals` で共通）
pub const SIGNALS_ENV: &str = "BTO_HARDWARE_ADIR01P_SIGNALS";

const AFTER_HELP: &str = "\
信号は、メーカーの送信設定アプリで記憶させて保存した CSV ファイル（または
usb_ir_remote_controller_advance.ini）から読みます。記憶番号（1〜32）か、アプリで付けた名前で指定します。

終了コード:
  0  成功
  1  基板が見つからない
  2  引数エラー（信号が見つからない、信号ファイルが読めない、基板があいまい、など）
  3  基板がコマンドを受け付けなかった
  4  通信エラー（タイムアウト、デバイスを開けない、など）
  130  send が Ctrl+C で中断された";

/// `bto_hardware adir01p ...`（別名 `ir`）
#[derive(Parser)]
#[command(
    name = "adir01p",
    visible_alias = "ir",
    about = "ADIR01P（USB赤外線リモコンアドバンス）で、記憶したリモコン信号を送信する（別名 ir）",
    after_help = AFTER_HELP,
    subcommand_required = true,
    arg_required_else_help = true
)]
pub struct Cli {
    /// 対象の基板のデバイスパス（list で表示されるもの）。1 台だけなら省略できる
    #[arg(short, long, global = true, env = DEVICE_ENV)]
    device: Option<String>,

    /// 信号ファイル（メーカーの送信設定アプリが保存した CSV）
    #[arg(short, long, global = true, env = SIGNALS_ENV, value_name = "FILE")]
    signals: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

// `bto_hardware mcp` に足す ADIR01P のフラグ（doc コメントにすると mcp の説明が上書きされるので普通のコメントにする）
#[derive(clap::Args, Debug)]
#[group(id = "adir01p_mcp")]
#[command(next_help_heading = "ADIR01P（赤外線リモコンアドバンス）")]
pub struct McpArgs {
    /// ADIR01P: device を省略したときの対象の基板のデバイスパス
    #[arg(long = "adir01p-device", env = DEVICE_ENV, value_name = "PATH")]
    pub adir01p_device: Option<String>,
    /// ADIR01P: 信号ファイル（メーカーの送信設定アプリが保存した CSV）。ツールを呼ぶたびに読み直す
    #[arg(long = "adir01p-signals", env = SIGNALS_ENV, value_name = "FILE")]
    pub adir01p_signals: Option<PathBuf>,
    /// ADIR01P: 送信できる信号を制限する（記憶番号か名前。例: 1,照明明るく）
    #[arg(
        long = "adir01p-allow-signals",
        value_delimiter = ',',
        value_name = "SIGNAL,..."
    )]
    pub adir01p_allow_signals: Option<Vec<String>>,
}

#[derive(Subcommand)]
enum Command {
    /// 接続中の基板をすべて表示する
    List,
    /// 基板が接続されているかを調べる（あれば終了コード 0、なければ 1）
    Probe,
    /// 信号ファイルに記憶されている信号を表示する（基板は使わない）
    Signals,
    /// 信号を送信する（例: send 1 / send 照明明るく --repeat 3）
    Send {
        /// 記憶番号（1〜32）またはアプリで付けた名前。複数指定すると順に送信する
        #[arg(value_name = "SIGNAL", required = true)]
        keys: Vec<String>,
        /// 全体を繰り返す回数（1〜20）
        #[arg(long, default_value_t = 1, value_name = "N")]
        repeat: u32,
        /// 送信と送信のあいだの間隔（ミリ秒、0〜10000）
        #[arg(long, default_value_t = ops::GAP_DEFAULT_MS, value_name = "MS")]
        gap: u64,
    },
    /// このツールと基板ファームウェアのバージョンを表示する
    Version,
}

struct Ctx {
    backend: Box<dyn Backend>,
    device: Option<String>,
    signals: Option<PathBuf>,
    timeout: Duration,
    json: bool,
    quiet: bool,
}

impl Ctx {
    fn board(&self) -> Result<Board> {
        ops::open_board(self.backend.as_ref(), self.device.as_deref(), self.timeout)
    }

    fn print_json(&self, v: &serde_json::Value) {
        println!("{}", serde_json::to_string(v).unwrap());
    }
}

/// `bto_hardware adir01p ...` を実行し、終了コードを返す（エラーの表示は呼び出し側で行う）。
pub fn run(cli: Cli, g: &Global) -> Result<i32> {
    let ctx = Ctx {
        backend: ops::backend_from_env()?,
        device: cli.device,
        signals: cli.signals,
        timeout: g.timeout,
        json: g.json,
        quiet: g.quiet,
    };

    match cli.command {
        Command::List => {
            let devs = ops::list(ctx.backend.as_ref(), ctx.timeout)?;
            if ctx.json {
                ctx.print_json(&json!({ "devices": devs }));
            } else if ctx.quiet {
            } else if devs.is_empty() {
                println!("ADIR01P は接続されていません");
            } else {
                for d in &devs {
                    println!(
                        "{}  fw={}  {}",
                        d.info.model,
                        d.firmware.as_deref().unwrap_or("?"),
                        d.error.as_deref().unwrap_or(&d.info.path),
                    );
                }
            }
            Ok(0)
        }
        Command::Probe => {
            let devs = ctx.backend.enumerate()?;
            let found: Vec<_> = devs
                .iter()
                .filter(|d| ctx.device.as_deref().is_none_or(|p| d.path == p))
                .collect();
            if ctx.json {
                ctx.print_json(&json!({ "found": !found.is_empty(), "devices": found }));
            } else if !ctx.quiet {
                if found.is_empty() {
                    println!("見つかりません");
                } else {
                    for d in &found {
                        println!("{}  {}", d.model, d.path);
                    }
                }
            }
            Ok(if found.is_empty() { 1 } else { 0 })
        }
        Command::Signals => {
            let all = ops::load_signals(ctx.signals.as_deref())?;
            let file = ctx.signals.as_deref().unwrap().display().to_string();
            if ctx.json {
                let list: Vec<_> = all.iter().map(|s| s.summary()).collect();
                ctx.print_json(&json!({ "file": file, "signals": list }));
            } else if !ctx.quiet {
                if all.is_empty() {
                    println!("{file} に記憶された信号はありません");
                }
                for s in &all {
                    println!(
                        "{:>2}  {}  {} kHz  {} 組  {:.1} ms",
                        s.slot,
                        signals::display_name(&s.name),
                        f64::from(s.freq) / 1000.0,
                        s.pairs.len(),
                        s.duration_ms()
                    );
                }
            }
            Ok(0)
        }
        Command::Send { keys, repeat, gap } => {
            ops::check_repeat(repeat)?;
            ops::check_gap(gap)?;
            let all = ops::load_signals(ctx.signals.as_deref())?;
            let chosen = ops::resolve(&all, &keys)?;
            let mut b = ctx.board()?;
            let cancel = Arc::new(AtomicBool::new(false));
            let flag = cancel.clone();
            let _ = ctrlc::set_handler(move || flag.store(true, Ordering::SeqCst));
            let report =
                ops::send_many(&mut b, &chosen, repeat, Duration::from_millis(gap), &cancel)?;
            if ctx.json {
                ctx.print_json(&serde_json::to_value(&report).unwrap());
            } else if !ctx.quiet {
                for s in &report.sent {
                    println!(
                        "送信しました: {} {} ({} kHz, {} 組, {:.1} ms)",
                        s.slot,
                        signals::display_name(&s.name),
                        f64::from(s.freq) / 1000.0,
                        s.pairs,
                        s.duration_ms
                    );
                }
            }
            Ok(0)
        }
        Command::Version => {
            let devs: Vec<_> = ops::list(ctx.backend.as_ref(), ctx.timeout)?
                .into_iter()
                .filter(|d| ctx.device.as_deref().is_none_or(|p| d.info.path == p))
                .collect();
            if ctx.device.is_some() && devs.is_empty() {
                return Err(Error::DeviceNotFound(
                    "指定されたデバイスパスの ADIR01P が見つかりません".into(),
                ));
            }
            if ctx.json {
                ctx.print_json(&json!({ "cli": env!("CARGO_PKG_VERSION"), "devices": devs }));
            } else if !ctx.quiet {
                println!("bto_hardware {}", env!("CARGO_PKG_VERSION"));
                for d in &devs {
                    println!(
                        "{} fw {}",
                        d.info.model,
                        d.firmware.as_deref().unwrap_or("?")
                    );
                }
            }
            Ok(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clap_definition_is_valid() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }
}
