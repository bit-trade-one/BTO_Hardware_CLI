//! ADUBRU の USB HID プロトコル（ハードウェアに依存しない部分）。
//!
//! 出典: https://github.com/bit-trade-one/ADUBRU-RelayControll
//! `Firmware/FW_Relay_v100_full_source.zip` の main.c / usb_config.h と、
//! `MultipleConnections/Firmware/FWver100_20241119Fix.zip`（複数台接続ファーム）。

use crate::error::{Error, Result};
use serde::Serialize;

pub const REPORT_LEN: usize = 64;
/// `0x31` の応答に含まれる状態の個数（5 回路版でも常に 9 個返る）
pub const STATE_SLOTS: usize = 9;

pub const CMD_VERSION: u8 = 0x56;
pub const CMD_READ_STATE: u8 = 0x31;
pub const CMD_SET_ALL: u8 = 0x32;
pub const CMD_SET_ONE: u8 = 0x33;

const ACK_OK: u8 = 0x00;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Model {
    #[serde(rename = "ADUBRU5")]
    Adubru5,
    #[serde(rename = "ADUBRU9")]
    Adubru9,
}

impl Model {
    pub fn channels(self) -> usize {
        match self {
            Model::Adubru5 => 5,
            Model::Adubru9 => 9,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Model::Adubru5 => "ADUBRU5",
            Model::Adubru9 => "ADUBRU9",
        }
    }

    /// 台番号 1〜5 に対応する PID。台番号 1 は標準ファームと同じ PID。
    pub fn pids(self) -> [u16; 5] {
        match self {
            Model::Adubru5 => [0x005E, 0x007F, 0x0080, 0x0081, 0x0082],
            Model::Adubru9 => [0x005F, 0x0084, 0x0085, 0x0086, 0x0087],
        }
    }

    pub fn pid(self, id: u8) -> Option<u16> {
        self.pids().get(usize::from(id).checked_sub(1)?).copied()
    }
}

pub const MODELS: [Model; 2] = [Model::Adubru5, Model::Adubru9];

/// PID から機種と台番号（1〜5）を求める。
pub fn identify(pid: u16) -> Option<(Model, u8)> {
    MODELS.iter().find_map(|&m| {
        let idx = m.pids().iter().position(|&p| p == pid)?;
        Some((m, idx as u8 + 1))
    })
}

fn report(head: &[u8]) -> [u8; REPORT_LEN] {
    // 未使用バイトはメーカーアプリに合わせて 0xFF で埋める
    let mut buf = [0xFF; REPORT_LEN];
    buf[..head.len()].copy_from_slice(head);
    buf
}

pub fn cmd_version() -> [u8; REPORT_LEN] {
    report(&[CMD_VERSION])
}

pub fn cmd_read_state() -> [u8; REPORT_LEN] {
    report(&[CMD_READ_STATE])
}

pub fn cmd_set_all(states: &[bool]) -> [u8; REPORT_LEN] {
    let mut head = vec![CMD_SET_ALL, states.len() as u8];
    head.extend(states.iter().map(|&on| on as u8));
    report(&head)
}

/// `index` は 0 始まり（ワイヤ上の番号）。
pub fn cmd_set_one(index: u8, on: bool) -> [u8; REPORT_LEN] {
    report(&[CMD_SET_ONE, index, on as u8])
}

pub fn parse_version(resp: &[u8; REPORT_LEN]) -> String {
    let body = &resp[1..];
    let end = body.iter().position(|&b| b == 0).unwrap_or(body.len());
    String::from_utf8_lossy(&body[..end]).into_owned()
}

/// `0x31` の応答を解釈する。`model` のリレー数と一致しなければエラー。
pub fn parse_state(resp: &[u8; REPORT_LEN], model: Model) -> Result<Vec<bool>> {
    let n = usize::from(resp[1]);
    if n != model.channels() {
        return Err(Error::Communication(format!(
            "リレー数が一致しません（{} のはずが、基板は {n} と応答しました）",
            model.name()
        )));
    }
    resp[2..2 + n]
        .iter()
        .map(|&b| match b {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Error::Communication(format!("不正な状態値 0x{b:02X}"))),
        })
        .collect()
}

/// `0x32` / `0x33` の応答を解釈する。
pub fn parse_ack(resp: &[u8; REPORT_LEN]) -> Result<()> {
    if resp[1] == ACK_OK {
        Ok(())
    } else {
        Err(Error::Rejected(format!(
            "基板がコマンド 0x{:02X} を受け付けませんでした（応答 0x{:02X}）",
            resp[0], resp[1]
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identify_standard_and_multi_pids() {
        assert_eq!(identify(0x005E), Some((Model::Adubru5, 1)));
        assert_eq!(identify(0x005F), Some((Model::Adubru9, 1)));
        assert_eq!(identify(0x007F), Some((Model::Adubru5, 2)));
        assert_eq!(identify(0x0082), Some((Model::Adubru5, 5)));
        assert_eq!(identify(0x0084), Some((Model::Adubru9, 2)));
        assert_eq!(identify(0x0087), Some((Model::Adubru9, 5)));
        // 0x0083 は欠番
        assert_eq!(identify(0x0083), None);
        assert_eq!(identify(0x1234), None);
    }

    #[test]
    fn pid_for_id() {
        assert_eq!(Model::Adubru9.pid(3), Some(0x0085));
        assert_eq!(Model::Adubru5.pid(0), None);
        assert_eq!(Model::Adubru5.pid(6), None);
    }

    #[test]
    fn encode_commands() {
        let v = cmd_version();
        assert_eq!(v[0], 0x56);
        assert_eq!(v[1], 0xFF);

        let s = cmd_set_all(&[true, false, true, false, false]);
        assert_eq!(&s[..7], &[0x32, 5, 1, 0, 1, 0, 0]);
        assert_eq!(s[7], 0xFF);

        let o = cmd_set_one(4, true);
        assert_eq!(&o[..3], &[0x33, 4, 1]);
    }

    #[test]
    fn decode_version() {
        let mut r = [0u8; REPORT_LEN];
        r[..6].copy_from_slice(&[0x56, b'0', b'.', b'0', b'.', b'1']);
        assert_eq!(parse_version(&r), "0.0.1");
    }

    #[test]
    fn decode_state() {
        let mut r = [0u8; REPORT_LEN];
        r[..11].copy_from_slice(&[0x31, 5, 1, 0, 0, 1, 0, 0, 0, 0, 0]);
        assert_eq!(
            parse_state(&r, Model::Adubru5).unwrap(),
            vec![true, false, false, true, false]
        );
        // 機種が違えばエラー
        assert!(parse_state(&r, Model::Adubru9).is_err());
    }

    #[test]
    fn decode_ack() {
        let mut r = [0u8; REPORT_LEN];
        r[0] = 0x33;
        assert!(parse_ack(&r).is_ok());
        r[1] = 0xFF;
        assert!(matches!(parse_ack(&r), Err(Error::Rejected(_))));
    }
}
