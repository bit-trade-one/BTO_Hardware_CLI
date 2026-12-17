use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::{ArgGroup, Parser, Subcommand};
use serde_json::json;

use super::device::{Backend, Board, Selector};
use super::ops::{self, Snapshot};
use crate::error::{Error, Result};
use crate::products::Global;

/// `--device` の環境変数（CLI と MCP の `--adubru-device` で共通）
pub const DEVICE_ENV: &str = "BTO_HARDWARE_ADUBRU_DEVICE";

const AFTER_HELP: &str = "\
チャンネル番号は 1 始まりです（ADUBRU5 は 1〜5、ADUBRU9 は 1〜9）。

終了コード:
  0  成功
  1  対象の基板が見つからない
  2  引数エラー（範囲外のチャンネル、対象の基板があいまい、など）
  3  基板がコマンドを受け付けなかった
  4  通信エラー（タイムアウト、デバイスを開けない、など）
  130  pulse が Ctrl+C で中断された（チャンネルは OFF に戻してある）";

/// `bto_hardware adubru ...`（別名 `relay`）
#[derive(Parser)]
#[command(
    name = "adubru",
    visible_alias = "relay",
    about = "ADUBRU（USB 接続リレー制御基板）を操作する（別名 relay）",
    after_help = AFTER_HELP,
    subcommand_required = true,
    arg_required_else_help = true
)]
pub struct Cli {
    /// 対象の基板: 5 / 9（機種）、5:2（機種:台番号）、またはデバイスパス
    #[arg(short, long, global = true, env = DEVICE_ENV)]
    device: Option<String>,

    #[command(subcommand)]
    command: Command,
}

// `bto_hardware mcp` に足す ADUBRU のフラグ（doc コメントにすると mcp の説明が上書きされるので普通のコメントにする）
#[derive(clap::Args, Debug)]
#[group(id = "adubru_mcp")]
#[command(next_help_heading = "ADUBRU（リレー基板）")]
pub struct McpArgs {
    /// ADUBRU: device を省略したときの対象の基板（5 / 9 / 5:2 / デバイスパス）
    #[arg(long = "adubru-device", env = DEVICE_ENV, value_name = "SEL")]
    pub adubru_device: Option<String>,
    /// ADUBRU: 操作できるチャンネルを制限する（例: 1,2,3）
    #[arg(
        long = "adubru-allow-channels",
        value_delimiter = ',',
        value_name = "CH,..."
    )]
    pub adubru_allow_channels: Option<Vec<u8>>,
}

#[derive(Subcommand)]
enum Command {
    /// 接続中の基板をすべて表示する
    List,
    /// 基板が接続されているかを調べる（あれば終了コード 0、なければ 1）
    Probe,
    /// リレーの状態を表示する（チャンネルを省略すると全チャンネル）
    Status {
        #[arg(value_name = "CH")]
        channels: Vec<String>,
    },
    /// チャンネルを設定する（例: set 1=on 3=off / set all=off / set --bits 10100）
    #[command(group(ArgGroup::new("what").required(true).args(["assignments", "bits"])))]
    Set {
        /// CH=STATE（STATE は on / off / 1 / 0、CH には all も使える）
        #[arg(value_name = "CH=STATE")]
        assignments: Vec<String>,
        /// CH1 から順に全チャンネルの状態を 0/1 で並べたもの（桁数はチャンネル数と同じ）
        #[arg(long, conflicts_with = "assignments")]
        bits: Option<String>,
    },
    /// チャンネルを ON にする（例: on 1 2 3 / on all）
    On {
        #[arg(value_name = "CH", required = true)]
        channels: Vec<String>,
    },
    /// チャンネルを OFF にする（例: off 2 / off all）
    Off {
        #[arg(value_name = "CH", required = true)]
        channels: Vec<String>,
    },
    /// チャンネルの状態を反転する
    Toggle {
        #[arg(value_name = "CH", required = true)]
        channels: Vec<String>,
    },
    /// 指定時間だけ ON にして OFF に戻す（例: pulse 1 3 --ms 100。元の状態にかかわらず OFF で終わる）
    Pulse {
        #[arg(value_name = "CH", required = true)]
        channels: Vec<String>,
        /// ON にしておく時間（ミリ秒、1〜120000）
        #[arg(long)]
        ms: u64,
    },
    /// 全チャンネルを初期状態（OFF）に戻す
    Reset,
    /// このツールと基板ファームウェアのバージョンを表示する
    Version,
}

/// チャンネル指定（数字または all）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChannelArg {
    All,
    One(u8),
}

fn parse_channel(s: &str) -> Result<ChannelArg> {
    let s = s.trim();
    if s.eq_ignore_ascii_case("all") {
        return Ok(ChannelArg::All);
    }
    s.parse::<u8>()
        .map(ChannelArg::One)
        .map_err(|_| Error::InvalidArgument(format!("チャンネルの指定が不正です: {s}")))
}

fn parse_state(s: &str) -> Result<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "on" | "1" => Ok(true),
        "off" | "0" => Ok(false),
        _ => Err(Error::InvalidArgument(format!(
            "状態は on / off / 1 / 0 で指定してください: {s}"
        ))),
    }
}

fn parse_assignment(s: &str) -> Result<(ChannelArg, bool)> {
    let (ch, st) = s
        .split_once('=')
        .ok_or_else(|| Error::InvalidArgument(format!("CH=STATE の形で指定してください: {s}")))?;
    Ok((parse_channel(ch)?, parse_state(st)?))
}

/// all を展開し、重複を除いた 1 始まりのチャンネル番号の列にする。
fn expand(args: &[ChannelArg], channels: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for a in args {
        match a {
            ChannelArg::All => out.extend(1..=channels as u8),
            ChannelArg::One(c) => out.push(*c),
        }
    }
    let mut seen = Vec::new();
    out.retain(|c| {
        let new = !seen.contains(c);
        seen.push(*c);
        new
    });
    out
}

fn parse_channels(args: &[String]) -> Result<Vec<ChannelArg>> {
    args.iter().map(|s| parse_channel(s)).collect()
}

struct Ctx {
    backend: Box<dyn Backend>,
    selector: Option<Selector>,
    timeout: Duration,
    json: bool,
    quiet: bool,
}

impl Ctx {
    fn board(&self) -> Result<Board> {
        ops::open_board(self.backend.as_ref(), self.selector.as_ref(), self.timeout)
    }

    fn print_json(&self, v: &serde_json::Value) {
        println!("{}", serde_json::to_string(v).unwrap());
    }

    fn print_snapshot(&self, s: &Snapshot) {
        if self.quiet {
            return;
        }
        if self.json {
            self.print_json(&serde_json::to_value(s).unwrap());
            return;
        }
        println!(
            "{} (fw {})",
            s.device.info.label(),
            s.device.firmware.as_deref().unwrap_or("?")
        );
        for c in &s.channels {
            println!("CH{} {}", c.ch, if c.state.is_on() { "ON" } else { "OFF" });
        }
    }
}

/// `bto_hardware adubru ...` を実行し、終了コードを返す（エラーの表示は呼び出し側で行う）。
pub fn run(cli: Cli, g: &Global) -> Result<i32> {
    let selector = cli.device.as_deref().map(Selector::parse).transpose()?;
    let ctx = Ctx {
        backend: ops::backend_from_env()?,
        selector,
        timeout: g.timeout,
        json: g.json,
        quiet: g.quiet,
    };

    match cli.command {
        Command::List => {
            let devs = ops::list(ctx.backend.as_ref(), ctx.timeout)?;
            if ctx.json {
                ctx.print_json(&json!({ "devices": devs }));
            } else if devs.is_empty() {
                if !ctx.quiet {
                    println!("ADUBRU は接続されていません");
                }
            } else if !ctx.quiet {
                for d in &devs {
                    println!(
                        "{:<11} --device {}:{}  pid=0x{:04X}  fw={}  {}",
                        d.info.label(),
                        d.info.model.channels(),
                        d.info.id,
                        d.info.pid,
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
                .filter(|d| match &ctx.selector {
                    None => true,
                    Some(s) => super::device::select(std::slice::from_ref(*d), Some(s)).is_ok(),
                })
                .collect();
            if ctx.json {
                ctx.print_json(&json!({ "found": !found.is_empty(), "devices": found }));
            } else if !ctx.quiet {
                if found.is_empty() {
                    println!("見つかりません");
                } else {
                    for d in &found {
                        println!("{}", d.label());
                    }
                }
            }
            Ok(if found.is_empty() { 1 } else { 0 })
        }
        Command::Status { channels } => {
            let args = parse_channels(&channels)?;
            let mut b = ctx.board()?;
            let only = expand(&args, b.channels());
            let snap = ops::snapshot(&mut b, &only)?;
            ctx.print_snapshot(&snap);
            Ok(0)
        }
        Command::Set { assignments, bits } => {
            let mut b = ctx.board()?;
            match bits {
                Some(bits) => ops::set_bits(&mut b, &bits)?,
                None => {
                    let parsed = assignments
                        .iter()
                        .map(|s| parse_assignment(s))
                        .collect::<Result<Vec<_>>>()?;
                    let mut changes: Vec<(u8, bool)> = Vec::new();
                    for (ch, on) in parsed {
                        for c in expand(&[ch], b.channels()) {
                            changes.retain(|(x, _)| *x != c);
                            changes.push((c, on));
                        }
                    }
                    ops::set(&mut b, &changes)?;
                }
            }
            ctx.print_snapshot(&ops::snapshot(&mut b, &[])?);
            Ok(0)
        }
        Command::On { channels } => switch(&ctx, &channels, true),
        Command::Off { channels } => switch(&ctx, &channels, false),
        Command::Toggle { channels } => {
            let args = parse_channels(&channels)?;
            let mut b = ctx.board()?;
            let chs = expand(&args, b.channels());
            ops::toggle(&mut b, &chs)?;
            ctx.print_snapshot(&ops::snapshot(&mut b, &[])?);
            Ok(0)
        }
        Command::Pulse { channels, ms } => {
            ops::check_pulse_ms(ms)?;
            let args = parse_channels(&channels)?;
            let mut b = ctx.board()?;
            let chs = expand(&args, b.channels());
            let cancel = Arc::new(AtomicBool::new(false));
            let flag = cancel.clone();
            let _ = ctrlc::set_handler(move || flag.store(true, Ordering::SeqCst));
            ops::pulse(&mut b, &chs, ms, &cancel)?;
            ctx.print_snapshot(&ops::snapshot(&mut b, &[])?);
            Ok(0)
        }
        Command::Reset => {
            let mut b = ctx.board()?;
            ops::reset(&mut b, None)?;
            ctx.print_snapshot(&ops::snapshot(&mut b, &[])?);
            Ok(0)
        }
        Command::Version => {
            let devs: Vec<_> = ops::list(ctx.backend.as_ref(), ctx.timeout)?
                .into_iter()
                .filter(|d| match &ctx.selector {
                    None => true,
                    Some(s) => {
                        super::device::select(std::slice::from_ref(&d.info), Some(s)).is_ok()
                    }
                })
                .collect();
            if ctx.selector.is_some() && devs.is_empty() {
                return Err(Error::DeviceNotFound(
                    "指定に合う ADUBRU が見つかりません".into(),
                ));
            }
            if ctx.json {
                ctx.print_json(&json!({ "cli": env!("CARGO_PKG_VERSION"), "devices": devs }));
            } else if !ctx.quiet {
                println!("bto_hardware {}", env!("CARGO_PKG_VERSION"));
                for d in &devs {
                    println!(
                        "{} fw {}",
                        d.info.label(),
                        d.firmware.as_deref().unwrap_or("?")
                    );
                }
            }
            Ok(0)
        }
    }
}

fn switch(ctx: &Ctx, channels: &[String], on: bool) -> Result<i32> {
    let args = parse_channels(channels)?;
    let mut b = ctx.board()?;
    let changes: Vec<(u8, bool)> = expand(&args, b.channels())
        .into_iter()
        .map(|c| (c, on))
        .collect();
    ops::set(&mut b, &changes)?;
    ctx.print_snapshot(&ops::snapshot(&mut b, &[])?);
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_args() {
        assert_eq!(parse_channel("all").unwrap(), ChannelArg::All);
        assert_eq!(parse_channel("3").unwrap(), ChannelArg::One(3));
        assert!(parse_channel("x").is_err());
        assert_eq!(
            expand(&[ChannelArg::One(2), ChannelArg::All], 5),
            vec![2, 1, 3, 4, 5]
        );
    }

    #[test]
    fn assignments() {
        assert_eq!(
            parse_assignment("1=on").unwrap(),
            (ChannelArg::One(1), true)
        );
        assert_eq!(parse_assignment("all=0").unwrap(), (ChannelArg::All, false));
        assert!(parse_assignment("1").is_err());
        assert!(parse_assignment("1=maybe").is_err());
    }

    #[test]
    fn clap_definition_is_valid() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }
}
