//! CLI と MCP で共有する操作。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::device::{self, Backend, Board, DeviceInfo};
use super::mock::{self, MockBackend};
use super::signals::{self, Signal, Summary};
use crate::error::{Error, Result};

pub const REPEAT_MAX: u32 = 20;
pub const GAP_MAX_MS: u64 = 10_000;
pub const GAP_DEFAULT_MS: u64 = 100;

/// モックの環境変数（どの製品のものでも）があればモック、なければ実機を使う。
/// 他の製品だけがモックに指定されているときは、この製品は 0 台のモックになる（実機には触らない）。
pub fn backend_from_env() -> Result<Box<dyn Backend>> {
    if crate::products::mock_mode() {
        let spec = std::env::var(mock::ENV).unwrap_or_default();
        Ok(Box::new(MockBackend::from_spec(&spec)?))
    } else {
        Ok(Box::new(device::HidBackend))
    }
}
pub fn open_board(backend: &dyn Backend, path: Option<&str>, timeout: Duration) -> Result<Board> {
    let devices = backend.enumerate()?;
    let info = device::select(&devices, path)?;
    Board::open(backend, info, timeout)
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceSummary {
    #[serde(flatten)]
    pub info: DeviceInfo,
    pub firmware: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 接続中の基板をすべて列挙し、ファームバージョンも読む。開けない基板は error に理由を入れる。
pub fn list(backend: &dyn Backend, timeout: Duration) -> Result<Vec<DeviceSummary>> {
    Ok(backend
        .enumerate()?
        .into_iter()
        .map(|info| {
            let fw =
                Board::open(backend, info.clone(), timeout).and_then(|mut b| b.firmware_version());
            match fw {
                Ok(v) => DeviceSummary {
                    info,
                    firmware: Some(v),
                    error: None,
                },
                Err(e) => DeviceSummary {
                    info,
                    firmware: None,
                    error: Some(e.to_string()),
                },
            }
        })
        .collect())
}

/// 信号ファイルを読む。指定がなければ引数エラー。
pub fn load_signals(path: Option<&Path>) -> Result<Vec<Signal>> {
    let path = path.ok_or_else(|| {
        Error::InvalidArgument(
            "信号ファイルを --signals（MCP では --adir01p-signals）か環境変数 BTO_HARDWARE_ADIR01P_SIGNALS で指定してください\
             （メーカーの送信設定アプリが保存した CSV、または usb_ir_remote_controller_advance.ini）"
                .into(),
        )
    })?;
    signals::load(path)
}

/// 指定された信号（記憶番号または名前）をすべて探す。1 つでも見つからなければエラー。
pub fn resolve(all: &[Signal], keys: &[String]) -> Result<Vec<Signal>> {
    if keys.is_empty() {
        return Err(Error::InvalidArgument(
            "送信する信号を指定してください".into(),
        ));
    }
    keys.iter()
        .map(|k| signals::find(all, k).cloned())
        .collect()
}

pub fn check_repeat(repeat: u32) -> Result<()> {
    if repeat == 0 || repeat > REPEAT_MAX {
        return Err(Error::InvalidArgument(format!(
            "繰り返し回数は 1〜{REPEAT_MAX} で指定してください（{repeat}）"
        )));
    }
    Ok(())
}

pub fn check_gap(ms: u64) -> Result<()> {
    if ms > GAP_MAX_MS {
        return Err(Error::InvalidArgument(format!(
            "送信の間隔は 0〜{GAP_MAX_MS} ms で指定してください（{ms} ms）"
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct SendReport {
    pub device: DeviceSummary,
    /// 送信した順の信号（繰り返した分も含む）
    pub sent: Vec<Summary>,
}

/// `signals` を順に送信し、それを `repeat` 回繰り返す。送信と送信のあいだは `gap` だけ空ける。
/// `cancel` が立ったら、次の送信を始めずに Interrupted を返す（送信の途中では止めない）。
pub fn send_many(
    board: &mut Board,
    signals: &[Signal],
    repeat: u32,
    gap: Duration,
    cancel: &AtomicBool,
) -> Result<SendReport> {
    check_repeat(repeat)?;
    if signals.is_empty() {
        return Err(Error::InvalidArgument(
            "送信する信号を指定してください".into(),
        ));
    }
    let firmware = board.firmware_version()?;
    let mut sent = Vec::new();
    for _ in 0..repeat {
        for s in signals {
            if !sent.is_empty() {
                wait(gap, cancel)?;
            }
            if cancel.load(Ordering::SeqCst) {
                return Err(Error::Interrupted);
            }
            board.send(s)?;
            sent.push(s.summary());
        }
    }
    Ok(SendReport {
        device: DeviceSummary {
            info: board.info.clone(),
            firmware: Some(firmware),
            error: None,
        },
        sent,
    })
}

fn wait(d: Duration, cancel: &AtomicBool) -> Result<()> {
    let end = Instant::now() + d;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Interrupted);
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(20)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(slot: u8, name: &str) -> Signal {
        Signal {
            slot,
            name: name.into(),
            freq: 38000,
            pairs: vec![(10, 10), (20, 20)],
        }
    }

    fn board(n: &str) -> (MockBackend, Board) {
        let be = MockBackend::from_spec(n).unwrap();
        let b = open_board(&be, None, Duration::from_millis(50)).unwrap();
        (be, b)
    }

    #[test]
    fn send_repeat_in_order() {
        let (be, mut b) = board("1");
        let s = [sig(1, "a"), sig(2, "b")];
        let r = send_many(&mut b, &s, 2, Duration::ZERO, &AtomicBool::new(false)).unwrap();
        let slots: Vec<u8> = r.sent.iter().map(|x| x.slot).collect();
        assert_eq!(slots, [1, 2, 1, 2]);
        assert_eq!(be.board(0).lock().unwrap().sent.len(), 4);
        assert_eq!(r.device.firmware.as_deref(), Some("mock"));
    }

    #[test]
    fn cancel_before_send() {
        let (be, mut b) = board("1");
        let r = send_many(
            &mut b,
            &[sig(1, "a")],
            1,
            Duration::ZERO,
            &AtomicBool::new(true),
        );
        assert!(matches!(r, Err(Error::Interrupted)));
        assert!(be.board(0).lock().unwrap().sent.is_empty());
    }

    #[test]
    fn limits() {
        assert!(check_repeat(0).is_err());
        assert!(check_repeat(20).is_ok());
        assert!(check_repeat(21).is_err());
        assert!(check_gap(10_000).is_ok());
        assert!(check_gap(10_001).is_err());
    }

    #[test]
    fn resolve_keys() {
        let all = [sig(1, "a"), sig(5, "b")];
        let r = resolve(&all, &["b".into(), "1".into()]).unwrap();
        assert_eq!(r.iter().map(|s| s.slot).collect::<Vec<_>>(), [5, 1]);
        assert!(matches!(
            resolve(&all, &["a".into(), "x".into()]),
            Err(Error::SignalNotFound(_))
        ));
        assert!(resolve(&all, &[]).is_err());
    }

    #[test]
    fn device_selection() {
        let be = MockBackend::from_spec("2").unwrap();
        assert!(matches!(
            open_board(&be, None, Duration::from_millis(50)),
            Err(Error::AmbiguousDevice(_))
        ));
        let b = open_board(&be, Some("mock://ADIR01P/2"), Duration::from_millis(50)).unwrap();
        assert_eq!(b.info.path, "mock://ADIR01P/2");
        assert!(matches!(
            open_board(
                &MockBackend::from_spec("").unwrap(),
                None,
                Duration::from_millis(50)
            ),
            Err(Error::DeviceNotFound(_))
        ));
    }
}
