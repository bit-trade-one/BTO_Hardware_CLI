//! CLI と MCP で共有する操作。

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::device::{self, Backend, Board, DeviceInfo, Selector};
use super::mock::{self, MockBackend};
use crate::error::{Error, Result};

pub const PULSE_MAX_MS: u64 = 120_000;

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
pub fn open_board(
    backend: &dyn Backend,
    selector: Option<&Selector>,
    timeout: Duration,
) -> Result<Board> {
    let devices = backend.enumerate()?;
    let info = device::select(&devices, selector)?;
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

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum State {
    On,
    Off,
}

impl State {
    pub fn is_on(self) -> bool {
        self == State::On
    }
    pub fn from_bool(on: bool) -> State {
        if on { State::On } else { State::Off }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Channel {
    pub ch: u8,
    pub state: State,
}

#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub device: DeviceSummary,
    pub channels: Vec<Channel>,
}

/// 状態を読み、`only` が空でなければそのチャンネルだけを返す。
pub fn snapshot(board: &mut Board, only: &[u8]) -> Result<Snapshot> {
    for &ch in only {
        device::check_channel(ch, board.info.model)?;
    }
    let fw = board.firmware_version()?;
    let states = board.read_state()?;
    let channels = states
        .iter()
        .enumerate()
        .map(|(i, &on)| Channel {
            ch: i as u8 + 1,
            state: State::from_bool(on),
        })
        .filter(|c| only.is_empty() || only.contains(&c.ch))
        .collect();
    Ok(Snapshot {
        device: DeviceSummary {
            info: board.info.clone(),
            firmware: Some(fw),
            error: None,
        },
        channels,
    })
}

/// チャンネルを設定する。1 チャンネルなら 0x33、2 チャンネル以上なら読んでから 0x32 で一度に書く。
pub fn set(board: &mut Board, changes: &[(u8, bool)]) -> Result<()> {
    if changes.is_empty() {
        return Err(Error::InvalidArgument(
            "設定するチャンネルがありません".into(),
        ));
    }
    for &(ch, _) in changes {
        device::check_channel(ch, board.info.model)?;
    }
    if let [(ch, on)] = changes {
        return board.set_one(*ch, *on);
    }
    let mut states = board.read_state()?;
    for &(ch, on) in changes {
        states[usize::from(ch) - 1] = on;
    }
    board.set_all(&states)
}

pub fn set_bits(board: &mut Board, bits: &str) -> Result<()> {
    let n = board.channels();
    if bits.len() != n {
        return Err(Error::InvalidArgument(format!(
            "--bits の桁数は {} のチャンネル数（{n}）と同じにしてください（{} 桁指定されました）",
            board.info.model.name(),
            bits.len()
        )));
    }
    let states = bits
        .chars()
        .map(|c| match c {
            '0' => Ok(false),
            '1' => Ok(true),
            _ => Err(Error::InvalidArgument(format!(
                "--bits には 0 と 1 だけを使えます（{bits}）"
            ))),
        })
        .collect::<Result<Vec<bool>>>()?;
    board.set_all(&states)
}

pub fn toggle(board: &mut Board, channels: &[u8]) -> Result<()> {
    if channels.is_empty() {
        return Err(Error::InvalidArgument(
            "反転するチャンネルがありません".into(),
        ));
    }
    for &ch in channels {
        device::check_channel(ch, board.info.model)?;
    }
    let mut states = board.read_state()?;
    for &ch in channels {
        let s = &mut states[usize::from(ch) - 1];
        *s = !*s;
    }
    board.set_all(&states)
}

/// 全チャンネルを OFF にする。`only` が Some なら、そのチャンネルだけを OFF にする。
pub fn reset(board: &mut Board, only: Option<&[u8]>) -> Result<()> {
    match only {
        None => {
            let off = vec![false; board.channels()];
            board.set_all(&off)
        }
        Some(chs) => {
            let changes: Vec<(u8, bool)> = chs
                .iter()
                .copied()
                .filter(|&c| usize::from(c) <= board.channels())
                .map(|c| (c, false))
                .collect();
            if changes.is_empty() {
                Ok(())
            } else {
                set(board, &changes)
            }
        }
    }
}

pub fn check_pulse_ms(ms: u64) -> Result<()> {
    if ms == 0 || ms > PULSE_MAX_MS {
        return Err(Error::InvalidArgument(format!(
            "パルス幅は 1〜{PULSE_MAX_MS} ms で指定してください（{ms} ms）"
        )));
    }
    Ok(())
}

/// `channels` を同時に ON にして `ms` だけ待ち、OFF に戻す。`cancel` が立ったら待つのをやめて OFF に戻す。
pub fn pulse(board: &mut Board, channels: &[u8], ms: u64, cancel: &AtomicBool) -> Result<()> {
    check_pulse_ms(ms)?;
    let on: Vec<(u8, bool)> = channels.iter().map(|&c| (c, true)).collect();
    let off: Vec<(u8, bool)> = channels.iter().map(|&c| (c, false)).collect();
    set(board, &on)?;
    let end = Instant::now() + Duration::from_millis(ms);
    let mut interrupted = false;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        if cancel.load(Ordering::SeqCst) {
            interrupted = true;
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(20)));
    }
    // 中断されても必ず OFF に戻す
    set(board, &off)?;
    if interrupted {
        Err(Error::Interrupted)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(spec: &str, sel: &str) -> (MockBackend, Board) {
        let be = MockBackend::from_spec(spec).unwrap();
        let s = Selector::parse(sel).unwrap();
        let b = open_board(&be, Some(&s), Duration::from_millis(50)).unwrap();
        (be, b)
    }

    fn states(b: &mut Board) -> Vec<bool> {
        b.read_state().unwrap()
    }

    #[test]
    fn set_single_uses_set_one() {
        let (be, mut b) = board("5", "5");
        set(&mut b, &[(3, true)]).unwrap();
        assert_eq!(be.board(0).lock().unwrap().log.last().unwrap()[0], 0x33);
        assert_eq!(states(&mut b), vec![false, false, true, false, false]);
    }

    #[test]
    fn set_multiple_uses_set_all() {
        let (be, mut b) = board("9", "9");
        set(&mut b, &[(1, true), (9, true)]).unwrap();
        assert_eq!(be.board(0).lock().unwrap().log.last().unwrap()[0], 0x32);
        let s = states(&mut b);
        assert!(s[0] && s[8] && !s[4]);
    }

    #[test]
    fn set_out_of_range_sends_nothing() {
        let (be, mut b) = board("5", "5");
        assert!(matches!(
            set(&mut b, &[(1, true), (6, true)]),
            Err(Error::InvalidArgument(_))
        ));
        assert!(be.board(0).lock().unwrap().log.is_empty());
    }

    #[test]
    fn bits() {
        let (_be, mut b) = board("5", "5");
        set_bits(&mut b, "10100").unwrap();
        assert_eq!(states(&mut b), vec![true, false, true, false, false]);
        assert!(set_bits(&mut b, "101000000").is_err());
        assert!(set_bits(&mut b, "1010x").is_err());
    }

    #[test]
    fn toggle_and_reset() {
        let (_be, mut b) = board("5", "5");
        toggle(&mut b, &[1, 2]).unwrap();
        toggle(&mut b, &[2]).unwrap();
        assert_eq!(states(&mut b), vec![true, false, false, false, false]);
        set(&mut b, &[(4, true)]).unwrap();
        reset(&mut b, Some(&[1, 2, 3])).unwrap();
        assert_eq!(states(&mut b), vec![false, false, false, true, false]);
        reset(&mut b, None).unwrap();
        assert_eq!(states(&mut b), vec![false; 5]);
    }

    #[test]
    fn pulse_returns_to_off() {
        let (be, mut b) = board("5", "5");
        pulse(&mut b, &[2], 30, &AtomicBool::new(false)).unwrap();
        assert_eq!(states(&mut b), vec![false; 5]);
        let mb = be.board(0);
        let log = &mb.lock().unwrap().log;
        let sets: Vec<_> = log
            .iter()
            .filter(|r| r[0] == 0x33)
            .map(|r| (r[1], r[2]))
            .collect();
        assert_eq!(sets, vec![(1, 1), (1, 0)]);
    }

    #[test]
    fn pulse_cancel_still_turns_off() {
        let (_be, mut b) = board("5", "5");
        let r = pulse(&mut b, &[1], 60_000, &AtomicBool::new(true));
        assert!(matches!(r, Err(Error::Interrupted)));
        assert_eq!(states(&mut b), vec![false; 5]);
    }

    #[test]
    fn pulse_multiple_switches_together() {
        let (be, mut b) = board("5", "5");
        set(&mut b, &[(5, true)]).unwrap();
        pulse(&mut b, &[1, 3], 30, &AtomicBool::new(false)).unwrap();
        assert_eq!(states(&mut b), vec![false, false, false, false, true]);
        let mb = be.board(0);
        let log = &mb.lock().unwrap().log;
        let alls: Vec<_> = log
            .iter()
            .filter(|r| r[0] == 0x32)
            .map(|r| r[2..7].to_vec())
            .collect();
        assert_eq!(alls, vec![vec![1, 0, 1, 0, 1], vec![0, 0, 0, 0, 1]]);
    }

    #[test]
    fn pulse_limits() {
        assert!(check_pulse_ms(0).is_err());
        assert!(check_pulse_ms(120_000).is_ok());
        assert!(check_pulse_ms(120_001).is_err());
    }

    #[test]
    fn multi_firmware_board_selected_by_id() {
        let (_be, mut b) = board("9,9:2,9:3", "9:3");
        assert_eq!(b.info.pid, 0x0085);
        assert_eq!(b.firmware_version().unwrap(), "1.0.0");
    }
}
