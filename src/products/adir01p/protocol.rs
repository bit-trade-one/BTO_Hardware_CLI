//! ADIR01P の USB HID プロトコルのうち、送信に使う部分（ハードウェアに依存しない部分）。
//!
//! 出典: https://github.com/bit-trade-one/ADIR01P-USB_IR_Remote_Controller_Advance
//! `App_source/ADIR01P_Trns_CT_Code_v12.zip` の Form1.cs（メーカーの送信設定アプリ）。
//! C# のコードは先頭に Report ID を付けた 65 バイトのバッファを使うので、`INBuffer[n]` はここでの `resp[n - 1]` にあたる。

use crate::error::{Error, Result};

pub const PID: u16 = 0x003A;
/// 複合デバイスのうち、ベンダー定義の HID インターフェース（MI_03）を使う
pub const INTERFACE: i32 = 3;
pub const REPORT_LEN: usize = 64;

pub const CMD_VERSION: u8 = 0x56;
pub const CMD_DATA_SET: u8 = 0x34;
pub const CMD_SEND: u8 = 0x35;
pub const CMD_STATUS: u8 = 0x38;

/// 0x34 の 1 回で送れる ON/OFF の組の数（メーカーアプリの `ir_send_data_usb_send_max_size`）
pub const CHUNK_PAIRS: usize = 14;
/// 基板のバッファに入る ON/OFF の組の最大数（`IR_DATA_BUFF_SIZE` 4800 = 2400 組 × 2）
pub const MAX_PAIRS: usize = 2400;

const ACK_OK: u8 = 0x00;

fn report(head: &[u8]) -> [u8; REPORT_LEN] {
    // 未使用バイトはメーカーアプリに合わせて 0xFF で埋める
    let mut buf = [0xFF; REPORT_LEN];
    buf[..head.len()].copy_from_slice(head);
    buf
}

pub fn cmd_version() -> [u8; REPORT_LEN] {
    report(&[CMD_VERSION])
}

pub fn cmd_status() -> [u8; REPORT_LEN] {
    report(&[CMD_STATUS])
}

/// 送信データの一部（`pos` 組目から最大 14 組）を書き込むコマンド。`total` は信号全体の組の数。
pub fn cmd_data_set(total: u16, pos: u16, pairs: &[(u16, u16)]) -> [u8; REPORT_LEN] {
    assert!(pairs.len() <= CHUNK_PAIRS);
    let mut head = vec![CMD_DATA_SET];
    head.extend(total.to_be_bytes());
    head.extend(pos.to_be_bytes());
    head.push(pairs.len() as u8);
    for &(on, off) in pairs {
        head.extend(on.to_be_bytes());
        head.extend(off.to_be_bytes());
    }
    report(&head)
}

/// 書き込んだデータの送信を始めるコマンド。
pub fn cmd_send(freq: u16, total: u16) -> [u8; REPORT_LEN] {
    let mut head = vec![CMD_SEND];
    head.extend(freq.to_be_bytes());
    head.extend(total.to_be_bytes());
    report(&head)
}

pub fn parse_version(resp: &[u8; REPORT_LEN]) -> String {
    let body = &resp[1..];
    let end = body.iter().position(|&b| b == 0).unwrap_or(body.len());
    String::from_utf8_lossy(&body[..end]).trim().to_string()
}

/// 0x38 の応答から「送信中」かどうかを読む（アプリは `INBuffer[3]` が 0 のときを未送信状態としている）。
pub fn parse_busy(resp: &[u8; REPORT_LEN]) -> bool {
    resp[2] != 0
}

/// 0x34 / 0x35 の応答を解釈する。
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
    fn encode_data_set() {
        let r = cmd_data_set(43, 28, &[(0x0050, 0x0026), (0x00D5, 0x0102)]);
        assert_eq!(
            &r[..14],
            &[
                0x34, 0, 43, 0, 28, 2, 0x00, 0x50, 0x00, 0x26, 0x00, 0xD5, 0x01, 0x02
            ]
        );
        assert_eq!(r[14], 0xFF);
        // 14 組で 6 + 56 = 62 バイト。64 バイトに収まる
        let full = cmd_data_set(14, 0, &[(1, 2); CHUNK_PAIRS]);
        assert_eq!(&full[60..62], &[0, 2]);
        assert_eq!(full[62], 0xFF);
    }

    #[test]
    fn encode_send() {
        let r = cmd_send(38000, 43);
        assert_eq!(&r[..5], &[0x35, 0x94, 0x70, 0, 43]);
        assert_eq!(r[5], 0xFF);
    }

    #[test]
    fn decode() {
        let mut r = [0u8; REPORT_LEN];
        r[..5].copy_from_slice(&[0x56, b'1', b'.', b'0', 0]);
        assert_eq!(parse_version(&r), "1.0");

        let mut s = [0u8; REPORT_LEN];
        s[0] = 0x38;
        assert!(!parse_busy(&s));
        s[2] = 1;
        assert!(parse_busy(&s));

        let mut a = [0u8; REPORT_LEN];
        a[0] = 0x35;
        assert!(parse_ack(&a).is_ok());
        a[1] = 0xFF;
        assert!(matches!(parse_ack(&a), Err(Error::Rejected(_))));
    }
}
