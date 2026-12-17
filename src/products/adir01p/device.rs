//! 基板の列挙・選択と、コマンドの送受信。

use std::time::{Duration, Instant};

use serde::Serialize;

use super::protocol::{self, REPORT_LEN};
use super::signals::Signal;
use crate::error::{Error, Result};
pub use crate::hid::Transport;
use crate::trace::{trace, trace_msg};

/// 基板を列挙して開く。
pub trait Backend: Send + Sync {
    fn enumerate(&self) -> Result<Vec<DeviceInfo>>;
    fn open(&self, info: &DeviceInfo) -> Result<Box<dyn Transport>>;
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceInfo {
    pub model: &'static str,
    #[serde(serialize_with = "hex_pid")]
    pub pid: u16,
    pub path: String,
}

pub const MODEL: &str = "ADIR01P";

fn hex_pid<S: serde::Serializer>(pid: &u16, s: S) -> std::result::Result<S::Ok, S::Error> {
    s.serialize_str(&format!("0x{pid:04X}"))
}

// ---------------------------------------------------------------------------
// 実機（共有の HID 層を通す）

/// 実機のバックエンド。`HidApi` は全製品で共有する（[`crate::hid`]）。
#[derive(Default)]
pub struct HidBackend;

/// 複合デバイス（マウス・キーボード・コンシューマー・ベンダー定義）のうち、ベンダー定義のインターフェースかどうか。
/// Usage Page が取れればそれで、取れなければインターフェース番号（MI_03）で判断する。
fn is_vendor_interface(usage_page: u16, interface: i32) -> bool {
    if usage_page != 0 {
        usage_page >= 0xFF00
    } else {
        interface == protocol::INTERFACE
    }
}

impl Backend for HidBackend {
    fn enumerate(&self) -> Result<Vec<DeviceInfo>> {
        let mut out: Vec<DeviceInfo> = crate::hid::hub()
            .enumerate()?
            .into_iter()
            .filter(|d| d.pid == protocol::PID)
            .filter(|d| is_vendor_interface(d.usage_page, d.interface))
            .map(|d| DeviceInfo {
                model: MODEL,
                pid: d.pid,
                path: d.path,
            })
            .collect();
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out.dedup_by(|a, b| a.path == b.path);
        Ok(out)
    }

    fn open(&self, info: &DeviceInfo) -> Result<Box<dyn Transport>> {
        crate::hid::hub().open(&info.path, MODEL)
    }
}

// ---------------------------------------------------------------------------
// 基板の選択

/// 指定に合う基板を 1 台だけ選ぶ。`path` が None なら接続中のすべてが候補。
/// 0 台なら DeviceNotFound、2 台以上なら AmbiguousDevice。
pub fn select(devices: &[DeviceInfo], path: Option<&str>) -> Result<DeviceInfo> {
    let found: Vec<&DeviceInfo> = devices
        .iter()
        .filter(|d| path.is_none_or(|p| d.path == p))
        .collect();
    match found.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(Error::DeviceNotFound(if devices.is_empty() {
            format!("{MODEL} が接続されていません")
        } else {
            format!("指定されたデバイスパスの {MODEL} が見つかりません")
        })),
        many => {
            let list: Vec<String> = many.iter().map(|d| format!("  {}", d.path)).collect();
            Err(Error::AmbiguousDevice(format!(
                "{MODEL} が複数見つかりました。--device でデバイスパスを指定してください:\n{}",
                list.join("\n")
            )))
        }
    }
}

// ---------------------------------------------------------------------------
// 1 台の基板との通信

/// 送信前に、前の送信が終わるのを待つ上限
const IDLE_WAIT_BEFORE: Duration = Duration::from_secs(5);
/// 送信後、信号の長さに加えて送信の終わりを待つ余裕
const IDLE_WAIT_MARGIN: Duration = Duration::from_secs(3);
/// 0x38 を問い合わせる間隔
const POLL_INTERVAL: Duration = Duration::from_millis(10);

pub struct Board {
    pub info: DeviceInfo,
    transport: Box<dyn Transport>,
    timeout: Duration,
}

impl Board {
    pub fn new(info: DeviceInfo, transport: Box<dyn Transport>, timeout: Duration) -> Self {
        Board {
            info,
            transport,
            timeout,
        }
    }

    pub fn open(backend: &dyn Backend, info: DeviceInfo, timeout: Duration) -> Result<Board> {
        let transport = backend.open(&info)?;
        Ok(Board::new(info, transport, timeout))
    }

    /// コマンドを送り、エコーが一致する応答を受け取る。`retry` なら、タイムアウトしたときに 1 回だけ再送する。
    fn exchange(&mut self, cmd: &[u8; REPORT_LEN], retry: bool) -> Result<[u8; REPORT_LEN]> {
        let first = self.exchange_once(cmd)?;
        let r = match first {
            Some(r) => Some(r),
            None if retry => self.exchange_once(cmd)?,
            None => None,
        };
        r.ok_or_else(|| {
            Error::Timeout(format!(
                "{MODEL} から応答がありません（コマンド 0x{:02X}）",
                cmd[0]
            ))
        })
    }

    fn exchange_once(&mut self, cmd: &[u8; REPORT_LEN]) -> Result<Option<[u8; REPORT_LEN]>> {
        let t = Instant::now();
        let r = self.exchange_inner(cmd);
        trace(&format!("exchange 0x{:02X}", cmd[0]), t);
        r
    }

    fn exchange_inner(&mut self, cmd: &[u8; REPORT_LEN]) -> Result<Option<[u8; REPORT_LEN]>> {
        let mut buf = [0u8; REPORT_LEN];
        // 前の通信の残りを捨てる
        for _ in 0..16 {
            if !self.transport.read_report(&mut buf, 0)? {
                break;
            }
        }
        self.transport.write_report(cmd)?;
        let deadline = Instant::now() + self.timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let ms = left.as_millis().clamp(1, i32::MAX as u128) as i32;
            if !self.transport.read_report(&mut buf, ms)? {
                return Ok(None);
            }
            // 他のプロセス（メーカーのアプリなど）あての応答が混ざることがあるので、エコーが一致するものだけを使う
            if buf[0] == cmd[0] {
                return Ok(Some(buf));
            }
        }
    }

    pub fn firmware_version(&mut self) -> Result<String> {
        let r = self.exchange(&protocol::cmd_version(), true)?;
        Ok(protocol::parse_version(&r))
    }

    /// 送信中かどうか（0x38）
    pub fn is_busy(&mut self) -> Result<bool> {
        let r = self.exchange(&protocol::cmd_status(), true)?;
        trace_msg(|| format!("status 0x38: {:02X} {:02X} {:02X}", r[1], r[2], r[3]));
        Ok(protocol::parse_busy(&r))
    }

    /// 送信中でなくなるまで待つ。`limit` を過ぎても送信中なら Timeout。
    pub fn wait_idle(&mut self, limit: Duration) -> Result<()> {
        let deadline = Instant::now() + limit;
        loop {
            if !self.is_busy()? {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(Error::Timeout(format!(
                    "{MODEL} が送信中のままです（{} ms 待ちました）",
                    limit.as_millis()
                )));
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    /// 信号を 1 回送信し、送信が終わるまで待つ。
    pub fn send(&mut self, signal: &Signal) -> Result<()> {
        let total = signal.pairs.len();
        if total == 0 || total > protocol::MAX_PAIRS {
            return Err(Error::InvalidArgument(format!(
                "信号の組の数 {total} は範囲外です（1〜{}）",
                protocol::MAX_PAIRS
            )));
        }
        let t = Instant::now();
        self.wait_idle(IDLE_WAIT_BEFORE)?;
        // データを 14 組ずつ書き込む。位置を含むので、タイムアウトしたら再送してよい
        for (i, chunk) in signal.pairs.chunks(protocol::CHUNK_PAIRS).enumerate() {
            let pos = i * protocol::CHUNK_PAIRS;
            let cmd = protocol::cmd_data_set(total as u16, pos as u16, chunk);
            let r = self.exchange(&cmd, true)?;
            protocol::parse_ack(&r)?;
        }
        // 送信開始は再送しない（電源ボタンなどを 2 回押したことになるため）
        let r = self.exchange(&protocol::cmd_send(signal.freq, total as u16), false)?;
        protocol::parse_ack(&r)?;
        let started = Instant::now();
        let length = Duration::from_secs_f64(signal.duration_ms() / 1000.0);
        self.wait_idle(length + IDLE_WAIT_MARGIN)?;
        // 状態がすぐに「送信中」にならない場合に備えて、少なくとも信号の長さだけは待つ
        let left = length.saturating_sub(started.elapsed());
        if !left.is_zero() {
            std::thread::sleep(left);
        }
        trace(&format!("send slot {}", signal.slot), t);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(path: &str) -> DeviceInfo {
        DeviceInfo {
            model: MODEL,
            pid: protocol::PID,
            path: path.into(),
        }
    }

    #[test]
    fn select_device() {
        let devs = vec![dev("a"), dev("b")];
        assert!(matches!(
            select(&devs, None),
            Err(Error::AmbiguousDevice(_))
        ));
        assert_eq!(select(&devs, Some("b")).unwrap().path, "b");
        assert!(matches!(
            select(&devs, Some("c")),
            Err(Error::DeviceNotFound(_))
        ));
        assert!(matches!(select(&[], None), Err(Error::DeviceNotFound(_))));
        assert!(select(&devs[..1], None).is_ok());
    }

    #[test]
    fn vendor_interface_filter() {
        assert!(is_vendor_interface(0xFF00, 3));
        assert!(!is_vendor_interface(0x0001, 0)); // マウス
        assert!(!is_vendor_interface(0x000C, 1)); // コンシューマー
        assert!(is_vendor_interface(0, 3));
        assert!(!is_vendor_interface(0, 2));
    }
}
