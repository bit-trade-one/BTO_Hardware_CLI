//! 実機なしでテストするためのモック。ファームウェア（main.c）の動作をそのまま再現する。
//!
//! 環境変数 `BTO_HARDWARE_ADUBRU_MOCK` に `5,9:2` のように機種[:台番号] を並べると、
//! 実機の代わりにモックの基板を使う（テスト用。状態はプロセス内だけで保持する）。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use super::device::{Backend, DeviceInfo, Transport};
use super::protocol::{self, Model, REPORT_LEN, STATE_SLOTS};
use crate::error::{Error, Result};

pub const ENV: &str = "BTO_HARDWARE_ADUBRU_MOCK";

#[derive(Debug)]
pub struct MockBoard {
    pub model: Model,
    pub relays: Vec<u8>,
    pub firmware: String,
    /// この数だけ応答を返さない（タイムアウトの再現）
    pub drop_replies: usize,
    /// 次の応答の前に、関係ないパケットを混ぜる（他プロセスの応答の再現）
    pub inject_noise: usize,
    /// 受け取ったコマンドの記録
    pub log: Vec<[u8; REPORT_LEN]>,
}

impl MockBoard {
    pub fn new(model: Model, firmware: &str) -> Self {
        MockBoard {
            model,
            relays: vec![0; model.channels()],
            firmware: firmware.into(),
            drop_replies: 0,
            inject_noise: 0,
            log: Vec::new(),
        }
    }

    /// main.c の USB データ通信部と同じ処理。
    fn handle(&mut self, rx: &[u8; REPORT_LEN]) -> Option<[u8; REPORT_LEN]> {
        let n = self.model.channels();
        let mut tx = [0u8; REPORT_LEN];
        tx[0] = rx[0];
        match rx[0] {
            protocol::CMD_VERSION => {
                let v = self.firmware.as_bytes();
                tx[1..1 + v.len()].copy_from_slice(v);
            }
            protocol::CMD_READ_STATE => {
                tx[1] = n as u8;
                for i in 0..STATE_SLOTS {
                    tx[2 + i] = self.relays.get(i).copied().unwrap_or(0);
                }
            }
            protocol::CMD_SET_ALL => {
                let ok = usize::from(rx[1]) == n && rx[2..2 + n].iter().all(|&b| b <= 1);
                if ok {
                    self.relays.copy_from_slice(&rx[2..2 + n]);
                }
                tx[1] = if ok { 0x00 } else { 0xFF };
            }
            protocol::CMD_SET_ONE => {
                let ok = usize::from(rx[1]) < n && rx[2] <= 1;
                if ok {
                    self.relays[usize::from(rx[1])] = rx[2];
                }
                tx[1] = if ok { 0x00 } else { 0xFF };
            }
            // 0x40〜0x42 はデバッグ用。それ以外のコマンドには応答しない
            0x40..=0x42 => {}
            _ => return None,
        }
        Some(tx)
    }
}

pub struct MockTransport {
    board: Arc<Mutex<MockBoard>>,
    inbox: VecDeque<[u8; REPORT_LEN]>,
}

impl MockTransport {
    pub fn new(board: Arc<Mutex<MockBoard>>) -> Self {
        MockTransport {
            board,
            inbox: VecDeque::new(),
        }
    }
}

impl Transport for MockTransport {
    fn write_report(&mut self, data: &[u8; REPORT_LEN]) -> Result<()> {
        let mut b = self.board.lock().unwrap();
        b.log.push(*data);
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
        if let Some(r) = b.handle(data) {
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
    /// `5,9:2` の形式。台番号を省略すると 1。
    pub fn from_spec(spec: &str) -> Result<Self> {
        let mut boards = Vec::new();
        for item in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (m, id) = item.split_once(':').unwrap_or((item, "1"));
            let model = match m {
                "5" => Model::Adubru5,
                "9" => Model::Adubru9,
                _ => {
                    return Err(Error::InvalidArgument(format!(
                        "{ENV} の指定が不正です: {item}"
                    )));
                }
            };
            let id: u8 = id
                .parse()
                .map_err(|_| Error::InvalidArgument(format!("{ENV} の指定が不正です: {item}")))?;
            let pid = model.pid(id).ok_or_else(|| {
                Error::InvalidArgument(format!("{ENV} の台番号が不正です: {item}"))
            })?;
            let fw = if id == 1 { "0.0.1" } else { "1.0.0" };
            boards.push((
                DeviceInfo {
                    model,
                    id,
                    pid,
                    path: format!("mock://{}/{id}", model.name()),
                },
                Arc::new(Mutex::new(MockBoard::new(model, fw))),
            ));
        }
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
        Ok(Box::new(MockTransport::new(b.clone())))
    }
}

#[cfg(test)]
mod tests {
    use super::super::device::Board;
    use super::*;
    use std::time::Duration;

    fn board(spec: &str) -> (MockBackend, Board) {
        let be = MockBackend::from_spec(spec).unwrap();
        let info = be.enumerate().unwrap()[0].clone();
        let b = Board::open(&be, info, Duration::from_millis(50)).unwrap();
        (be, b)
    }

    #[test]
    fn firmware_semantics_adubru5() {
        let (_be, mut b) = board("5");
        assert_eq!(b.firmware_version().unwrap(), "0.0.1");
        assert_eq!(b.read_state().unwrap(), vec![false; 5]);
        b.set_one(5, true).unwrap();
        b.set_all(&[true, false, true, false, true]).unwrap();
        assert_eq!(
            b.read_state().unwrap(),
            vec![true, false, true, false, true]
        );
        // 範囲外は送信前に弾く
        assert!(matches!(b.set_one(6, true), Err(Error::InvalidArgument(_))));
        assert!(matches!(
            b.set_all(&[false; 9]),
            Err(Error::InvalidArgument(_))
        ));
    }

    #[test]
    fn firmware_rejects_bad_commands() {
        let mut m = MockBoard::new(Model::Adubru5, "0.0.1");
        // リレー数の不一致
        let r = m.handle(&protocol::cmd_set_all(&[false; 9])).unwrap();
        assert_eq!(r[1], 0xFF);
        // 0 始まりで 5 は範囲外
        let r = m.handle(&protocol::cmd_set_one(5, true)).unwrap();
        assert_eq!(r[1], 0xFF);
    }

    #[test]
    fn adubru9_channels() {
        let (_be, mut b) = board("9");
        b.set_one(9, true).unwrap();
        let s = b.read_state().unwrap();
        assert_eq!(s.len(), 9);
        assert!(s[8]);
    }

    #[test]
    fn retry_once_on_timeout() {
        let (be, mut b) = board("5");
        be.board(0).lock().unwrap().drop_replies = 1;
        assert!(b.read_state().is_ok());
        be.board(0).lock().unwrap().drop_replies = 2;
        assert!(matches!(b.read_state(), Err(Error::Timeout(_))));
    }

    #[test]
    fn ignores_foreign_replies() {
        let (be, mut b) = board("5");
        be.board(0).lock().unwrap().inject_noise = 1;
        assert_eq!(b.firmware_version().unwrap(), "0.0.1");
    }

    #[test]
    fn wire_index_is_zero_based() {
        let (be, mut b) = board("5");
        b.set_one(1, true).unwrap();
        let mb = be.board(0);
        let log = &mb.lock().unwrap().log;
        assert_eq!(&log.last().unwrap()[..3], &[0x33, 0, 1]);
    }
}
