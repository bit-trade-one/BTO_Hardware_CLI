//! 実機なしでテストするためのモック。
//!
//! ファームウェアのソースは公開されていないので、動作はメーカーの送信設定アプリ（Form1.cs）が
//! 送るコマンドと、応答の読み方から推定したもの。
//!
//! 環境変数 `BTO_HARDWARE_ADIR01P_MOCK` に台数（`1` など）を入れると、実機の代わりにモックの基板を使う（テスト用）。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use super::device::{Backend, DeviceInfo, MODEL, Transport};
use super::protocol::{self, CHUNK_PAIRS, MAX_PAIRS, REPORT_LEN};
use crate::error::{Error, Result};

pub const ENV: &str = "BTO_HARDWARE_ADIR01P_MOCK";
pub const MOCK_FIRMWARE: &str = "mock";

#[derive(Debug, Default)]
pub struct MockBoard {
    /// 書き込み中の信号の組の数
    total: usize,
    buffer: Vec<(u16, u16)>,
    loaded: Vec<bool>,
    /// 0x38 にあと何回「送信中」と答えるか
    pub busy_polls: usize,
    /// 送信したあと、何回「送信中」と答えるか
    pub busy_after_send: usize,
    /// 送信した信号の記録（周波数, ON/OFF の組）
    pub sent: Vec<(u16, Vec<(u16, u16)>)>,
    /// この数だけ応答を返さない（タイムアウトの再現）
    pub drop_replies: usize,
    /// このコマンドの応答を、指定の回数だけ返さない
    pub drop_command: Option<(u8, usize)>,
    /// 次の応答の前に、関係ないパケットを混ぜる（他プロセスの応答の再現）
    pub inject_noise: usize,
    /// 受け取ったコマンドの記録
    pub log: Vec<[u8; REPORT_LEN]>,
}

fn be16(b: &[u8]) -> usize {
    usize::from(u16::from_be_bytes([b[0], b[1]]))
}

impl MockBoard {
    pub fn new() -> Self {
        MockBoard {
            busy_after_send: 2,
            ..Default::default()
        }
    }

    fn handle(&mut self, rx: &[u8; REPORT_LEN]) -> Option<[u8; REPORT_LEN]> {
        let mut tx = [0u8; REPORT_LEN];
        tx[0] = rx[0];
        match rx[0] {
            protocol::CMD_VERSION => {
                let v = MOCK_FIRMWARE.as_bytes();
                tx[1..1 + v.len()].copy_from_slice(v);
            }
            protocol::CMD_STATUS => {
                tx[2] = (self.busy_polls > 0) as u8;
                self.busy_polls = self.busy_polls.saturating_sub(1);
            }
            protocol::CMD_DATA_SET => {
                let (total, pos, n) = (be16(&rx[1..3]), be16(&rx[3..5]), usize::from(rx[5]));
                let ok = n <= CHUNK_PAIRS && total > 0 && total <= MAX_PAIRS && pos + n <= total;
                if ok {
                    if total != self.total {
                        self.total = total;
                        self.buffer = vec![(0, 0); total];
                        self.loaded = vec![false; total];
                    }
                    for i in 0..n {
                        let b = &rx[6 + i * 4..10 + i * 4];
                        self.buffer[pos + i] = (be16(&b[0..2]) as u16, be16(&b[2..4]) as u16);
                        self.loaded[pos + i] = true;
                    }
                }
                tx[1] = if ok { 0x00 } else { 0xFF };
            }
            protocol::CMD_SEND => {
                let (freq, size) = (be16(&rx[1..3]) as u16, be16(&rx[3..5]));
                let ok =
                    freq > 0 && size > 0 && size == self.total && self.loaded.iter().all(|&l| l);
                if ok {
                    self.sent.push((freq, self.buffer.clone()));
                    self.busy_polls = self.busy_after_send;
                    self.loaded.fill(false);
                }
                tx[1] = if ok { 0x00 } else { 0xFF };
            }
            _ => return None,
        }
        Some(tx)
    }
}

pub struct MockTransport {
    board: Arc<Mutex<MockBoard>>,
    inbox: VecDeque<[u8; REPORT_LEN]>,
}

impl Transport for MockTransport {
    fn write_report(&mut self, data: &[u8; REPORT_LEN]) -> Result<()> {
        let mut b = self.board.lock().unwrap();
        b.log.push(*data);
        let reply = b.handle(data);
        if let Some((cmd, n)) = b.drop_command
            && cmd == data[0]
            && n > 0
        {
            b.drop_command = Some((cmd, n - 1));
            return Ok(());
        }
        if b.drop_replies > 0 {
            b.drop_replies -= 1;
            return Ok(());
        }
        if b.inject_noise > 0 {
            b.inject_noise -= 1;
            let mut noise = [0u8; REPORT_LEN];
            noise[0] = 0x99;
            self.inbox.push_back(noise);
        }
        if let Some(r) = reply {
            self.inbox.push_back(r);
        }
        Ok(())
    }

    fn read_report(&mut self, buf: &mut [u8; REPORT_LEN], _timeout_ms: i32) -> Result<bool> {
        match self.inbox.pop_front() {
            Some(r) => {
                *buf = r;
                Ok(true)
            }
            None => Ok(false),
        }
    }
}

pub struct MockBackend {
    boards: Vec<(DeviceInfo, Arc<Mutex<MockBoard>>)>,
}

impl MockBackend {
    /// 台数を指定する（空なら 0 台）。
    pub fn from_spec(spec: &str) -> Result<Self> {
        let spec = spec.trim();
        let n: usize = if spec.is_empty() {
            0
        } else {
            spec.parse().ok().filter(|&n| n <= 8).ok_or_else(|| {
                Error::InvalidArgument(format!("{ENV} には台数（0〜8）を指定してください: {spec}"))
            })?
        };
        let boards = (1..=n)
            .map(|i| {
                (
                    DeviceInfo {
                        model: MODEL,
                        pid: protocol::PID,
                        path: format!("mock://{MODEL}/{i}"),
                    },
                    Arc::new(Mutex::new(MockBoard::new())),
                )
            })
            .collect();
        Ok(MockBackend { boards })
    }

    #[cfg(test)]
    pub fn board(&self, index: usize) -> Arc<Mutex<MockBoard>> {
        self.boards[index].1.clone()
    }
}

impl Backend for MockBackend {
    fn enumerate(&self) -> Result<Vec<DeviceInfo>> {
        Ok(self.boards.iter().map(|(i, _)| i.clone()).collect())
    }

    fn open(&self, info: &DeviceInfo) -> Result<Box<dyn Transport>> {
        let (_, b) = self
            .boards
            .iter()
            .find(|(i, _)| i.path == info.path)
            .ok_or_else(|| Error::DeviceNotFound(format!("{} が見つかりません", info.path)))?;
        Ok(Box::new(MockTransport {
            board: b.clone(),
            inbox: VecDeque::new(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::super::device::Board;
    use super::super::signals::Signal;
    use super::*;
    use std::time::Duration;

    fn board() -> (MockBackend, Board) {
        let be = MockBackend::from_spec("1").unwrap();
        let info = be.enumerate().unwrap()[0].clone();
        let b = Board::open(&be, info, Duration::from_millis(50)).unwrap();
        (be, b)
    }

    fn signal(n: usize) -> Signal {
        Signal {
            slot: 1,
            name: "test".into(),
            freq: 38000,
            // 短くしてテストを速くする
            pairs: (0..n).map(|i| (i as u16 + 1, 2)).collect(),
        }
    }

    fn commands(be: &MockBackend) -> Vec<u8> {
        be.board(0)
            .lock()
            .unwrap()
            .log
            .iter()
            .map(|r| r[0])
            .collect()
    }

    #[test]
    fn send_in_chunks_of_14() {
        let (be, mut b) = board();
        let s = signal(43);
        b.send(&s).unwrap();
        let mb = be.board(0);
        let m = mb.lock().unwrap();
        assert_eq!(m.sent, vec![(38000, s.pairs.clone())]);
        let chunks: Vec<(usize, usize)> = m
            .log
            .iter()
            .filter(|r| r[0] == 0x34)
            .map(|r| (be16(&r[3..5]), usize::from(r[5])))
            .collect();
        assert_eq!(chunks, vec![(0, 14), (14, 14), (28, 14), (42, 1)]);
        // 送信前に状態を見て、送信後は送信中でなくなるまで問い合わせる
        let cmds: Vec<u8> = m.log.iter().map(|r| r[0]).collect();
        assert_eq!(cmds[0], 0x38);
        let send_at = cmds.iter().position(|&c| c == 0x35).unwrap();
        assert_eq!(&cmds[send_at + 1..], &[0x38, 0x38, 0x38]);
    }

    #[test]
    fn waits_until_previous_send_finishes() {
        let (be, mut b) = board();
        be.board(0).lock().unwrap().busy_polls = 3;
        b.send(&signal(1)).unwrap();
        assert_eq!(&commands(&be)[..5], &[0x38, 0x38, 0x38, 0x38, 0x34]);
    }

    #[test]
    fn busy_forever_is_timeout() {
        let (be, mut b) = board();
        be.board(0).lock().unwrap().busy_polls = usize::MAX;
        let t = std::time::Instant::now();
        assert!(matches!(
            b.wait_idle(Duration::from_millis(100)),
            Err(Error::Timeout(_))
        ));
        assert!(t.elapsed() >= Duration::from_millis(100));
    }

    #[test]
    fn send_command_is_never_retried() {
        let (be, mut b) = board();
        be.board(0).lock().unwrap().drop_command = Some((0x35, usize::MAX));
        assert!(matches!(b.send(&signal(20)), Err(Error::Timeout(_))));
        let cmds = commands(&be);
        assert_eq!(cmds.iter().filter(|&&c| c == 0x35).count(), 1);
        // 基板は受け取っているので、送信は 1 回だけ行われている
        assert_eq!(be.board(0).lock().unwrap().sent.len(), 1);
    }

    #[test]
    fn data_set_is_retried_once() {
        let (be, mut b) = board();
        // 0x34 の 1 回目の応答を落とす
        be.board(0).lock().unwrap().drop_command = Some((0x34, 1));
        b.send(&signal(3)).unwrap();
        assert_eq!(be.board(0).lock().unwrap().sent.len(), 1);
        assert_eq!(commands(&be).iter().filter(|&&c| c == 0x34).count(), 2);
    }

    #[test]
    fn ignores_foreign_replies() {
        let (be, mut b) = board();
        be.board(0).lock().unwrap().inject_noise = 1;
        assert_eq!(b.firmware_version().unwrap(), MOCK_FIRMWARE);
    }

    #[test]
    fn firmware_rejects_incomplete_data() {
        let mut m = MockBoard::new();
        // 全部書き込む前の送信開始は NG
        let r = m
            .handle(&protocol::cmd_data_set(20, 0, &[(1, 1); 14]))
            .unwrap();
        assert_eq!(r[1], 0);
        let r = m.handle(&protocol::cmd_send(38000, 20)).unwrap();
        assert_eq!(r[1], 0xFF);
        // 範囲外の位置
        let r = m
            .handle(&protocol::cmd_data_set(20, 14, &[(1, 1); 7]))
            .unwrap();
        assert_eq!(r[1], 0xFF);
    }
}
