//! 基板の列挙・選択と、コマンドの送受信。

use std::time::{Duration, Instant};

use serde::Serialize;

use super::protocol::{self, Model, REPORT_LEN};
use crate::error::{Error, Result};
pub use crate::hid::Transport;
pub use crate::trace::trace;

/// 基板を列挙して開く。
pub trait Backend: Send + Sync {
    fn enumerate(&self) -> Result<Vec<DeviceInfo>>;
    fn open(&self, info: &DeviceInfo) -> Result<Box<dyn Transport>>;
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceInfo {
    pub model: Model,
    /// 台番号（1〜5）。標準ファームの基板は 1。
    pub id: u8,
    #[serde(serialize_with = "hex_pid")]
    pub pid: u16,
    pub path: String,
}

fn hex_pid<S: serde::Serializer>(pid: &u16, s: S) -> std::result::Result<S::Ok, S::Error> {
    s.serialize_str(&format!("0x{pid:04X}"))
}

impl DeviceInfo {
    pub fn label(&self) -> String {
        format!("{} #{}", self.model.name(), self.id)
    }
}

// ---------------------------------------------------------------------------
// 実機（共有の HID 層を通す）

/// 実機のバックエンド。`HidApi` は全製品で共有する（[`crate::hid`]）。
#[derive(Default)]
pub struct HidBackend;

impl Backend for HidBackend {
    fn enumerate(&self) -> Result<Vec<DeviceInfo>> {
        let mut out: Vec<DeviceInfo> = crate::hid::hub()
            .enumerate()?
            .into_iter()
            .filter_map(|d| {
                let (model, id) = protocol::identify(d.pid)?;
                Some(DeviceInfo {
                    model,
                    id,
                    pid: d.pid,
                    path: d.path,
                })
            })
            .collect();
        out.sort_by(|a, b| (a.model.name(), a.id, &a.path).cmp(&(b.model.name(), b.id, &b.path)));
        out.dedup_by(|a, b| a.path == b.path);
        Ok(out)
    }

    fn open(&self, info: &DeviceInfo) -> Result<Box<dyn Transport>> {
        crate::hid::hub().open(&info.path, &info.label())
    }
}

// ---------------------------------------------------------------------------
// 基板の選択

/// `--device` の指定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selector {
    Model(Model),
    ModelId(Model, u8),
    Path(String),
}

impl Selector {
    /// `5` / `9` / `5:2` / `ADUBRU9` / `adubru9:3` / それ以外はデバイスパスとみなす。
    pub fn parse(s: &str) -> Result<Selector> {
        let s = s.trim();
        if s.is_empty() {
            return Err(Error::InvalidArgument("--device が空です".into()));
        }
        let (head, id) = match s.split_once(':') {
            Some((h, i)) if !i.is_empty() && i.chars().all(|c| c.is_ascii_digit()) => (h, Some(i)),
            _ => (s, None),
        };
        let model = match head.to_ascii_lowercase().as_str() {
            "5" | "adubru5" => Some(Model::Adubru5),
            "9" | "adubru9" => Some(Model::Adubru9),
            _ => None,
        };
        match (model, id) {
            (Some(m), None) => Ok(Selector::Model(m)),
            (Some(m), Some(i)) => {
                let id: u8 = i.parse().unwrap_or(0);
                if m.pid(id).is_none() {
                    return Err(Error::InvalidArgument(format!(
                        "台番号は 1〜5 で指定してください（{s}）"
                    )));
                }
                Ok(Selector::ModelId(m, id))
            }
            (None, _) => Ok(Selector::Path(s.to_string())),
        }
    }

    fn matches(&self, d: &DeviceInfo) -> bool {
        match self {
            Selector::Model(m) => d.model == *m,
            Selector::ModelId(m, id) => d.model == *m && d.id == *id,
            Selector::Path(p) => d.path == *p,
        }
    }
}

/// 指定に合う基板を 1 台だけ選ぶ。0 台なら DeviceNotFound、2 台以上なら AmbiguousDevice。
pub fn select(devices: &[DeviceInfo], selector: Option<&Selector>) -> Result<DeviceInfo> {
    let found: Vec<&DeviceInfo> = devices
        .iter()
        .filter(|d| selector.is_none_or(|s| s.matches(d)))
        .collect();
    match found.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(Error::DeviceNotFound(if devices.is_empty() {
            "ADUBRU が接続されていません".into()
        } else {
            "指定に合う ADUBRU が見つかりません".into()
        })),
        many => {
            let list: Vec<String> = many
                .iter()
                .map(|d| format!("  {}:{}  ({})", d.model.channels(), d.id, d.label()))
                .collect();
            Err(Error::AmbiguousDevice(format!(
                "複数の基板が見つかりました。--device で指定してください:\n{}",
                list.join("\n")
            )))
        }
    }
}

// ---------------------------------------------------------------------------
// 1 台の基板との通信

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

    pub fn channels(&self) -> usize {
        self.info.model.channels()
    }

    /// コマンドを送り、エコーが一致する応答を受け取る。タイムアウトしたら 1 回だけ再送する。
    fn exchange(&mut self, cmd: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN]> {
        match self.exchange_once(cmd)? {
            Some(r) => Ok(r),
            None => self.exchange_once(cmd)?.ok_or_else(|| {
                Error::Timeout(format!(
                    "{} から応答がありません（コマンド 0x{:02X}）",
                    self.info.label(),
                    cmd[0]
                ))
            }),
        }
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
            // 他のプロセスあての応答が混ざることがあるので、エコーが一致するものだけを使う
            if buf[0] == cmd[0] {
                return Ok(Some(buf));
            }
        }
    }

    pub fn firmware_version(&mut self) -> Result<String> {
        let r = self.exchange(&protocol::cmd_version())?;
        Ok(protocol::parse_version(&r))
    }

    pub fn read_state(&mut self) -> Result<Vec<bool>> {
        let r = self.exchange(&protocol::cmd_read_state())?;
        protocol::parse_state(&r, self.info.model)
    }

    pub fn set_all(&mut self, states: &[bool]) -> Result<()> {
        if states.len() != self.channels() {
            return Err(Error::InvalidArgument(format!(
                "{} のチャンネル数は {} です（{} 個指定されました）",
                self.info.model.name(),
                self.channels(),
                states.len()
            )));
        }
        let r = self.exchange(&protocol::cmd_set_all(states))?;
        protocol::parse_ack(&r)
    }

    /// `ch` は 1 始まり。
    pub fn set_one(&mut self, ch: u8, on: bool) -> Result<()> {
        check_channel(ch, self.info.model)?;
        let r = self.exchange(&protocol::cmd_set_one(ch - 1, on))?;
        protocol::parse_ack(&r)
    }
}

pub fn check_channel(ch: u8, model: Model) -> Result<()> {
    if ch == 0 || usize::from(ch) > model.channels() {
        return Err(Error::InvalidArgument(format!(
            "チャンネル {ch} は範囲外です（{} は 1〜{}）",
            model.name(),
            model.channels()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(model: Model, id: u8) -> DeviceInfo {
        DeviceInfo {
            model,
            id,
            pid: model.pid(id).unwrap(),
            path: format!("p{}-{id}", model.channels()),
        }
    }

    #[test]
    fn parse_selector() {
        assert_eq!(
            Selector::parse("5").unwrap(),
            Selector::Model(Model::Adubru5)
        );
        assert_eq!(
            Selector::parse("ADUBRU9").unwrap(),
            Selector::Model(Model::Adubru9)
        );
        assert_eq!(
            Selector::parse("5:2").unwrap(),
            Selector::ModelId(Model::Adubru5, 2)
        );
        assert_eq!(
            Selector::parse("adubru9:5").unwrap(),
            Selector::ModelId(Model::Adubru9, 5)
        );
        assert!(Selector::parse("9:6").is_err());
        assert!(Selector::parse("9:0").is_err());
        assert_eq!(
            Selector::parse(r"\\?\hid#vid_22ea&pid_005e").unwrap(),
            Selector::Path(r"\\?\hid#vid_22ea&pid_005e".into())
        );
    }

    #[test]
    fn select_device() {
        let devs = vec![
            dev(Model::Adubru5, 1),
            dev(Model::Adubru5, 2),
            dev(Model::Adubru9, 1),
        ];
        // 指定なしで複数台 → あいまい
        assert!(matches!(
            select(&devs, None),
            Err(Error::AmbiguousDevice(_))
        ));
        // 機種だけでも 2 台あればあいまい
        let s = Selector::Model(Model::Adubru5);
        assert!(matches!(
            select(&devs, Some(&s)),
            Err(Error::AmbiguousDevice(_))
        ));
        // 機種:台番号（複数台接続ファームの PID）
        let s = Selector::parse("5:2").unwrap();
        assert_eq!(select(&devs, Some(&s)).unwrap().pid, 0x007F);
        let s = Selector::Model(Model::Adubru9);
        assert_eq!(select(&devs, Some(&s)).unwrap().id, 1);
        let s = Selector::parse("9:3").unwrap();
        assert!(matches!(
            select(&devs, Some(&s)),
            Err(Error::DeviceNotFound(_))
        ));
        assert!(matches!(select(&[], None), Err(Error::DeviceNotFound(_))));
        let one = vec![dev(Model::Adubru5, 1)];
        assert!(select(&one, None).is_ok());
    }

    #[test]
    fn channel_range() {
        assert!(check_channel(5, Model::Adubru5).is_ok());
        assert!(check_channel(6, Model::Adubru5).is_err());
        assert!(check_channel(9, Model::Adubru9).is_ok());
        assert!(check_channel(10, Model::Adubru9).is_err());
        assert!(check_channel(0, Model::Adubru9).is_err());
    }
}
