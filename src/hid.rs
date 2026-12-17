//! 全製品で共有する HID 層。
//!
//! hidapi は 1 プロセスに `HidApi` を 1 つしか作れない（2 つ目の `HidApi::new()` は
//! `InitializationError` になる）。そこで、このモジュールがプロセスで 1 つの `HidApi` を持ち、
//! 各製品はここを通して列挙し、デバイスを開く。
//!
//! `HidApi::new()` は PC 上の全 HID 機器を列挙して文字列情報まで読むので、Windows ではつないでいる
//! HID 機器の数に応じて 0.5 秒以上かかることがある（hidapi 2.6.7 では `disable_device_discovery()` も効かない）。
//! そこで最初の 1 回だけ `new()` し、2 回目以降の列挙は VID（ビット・トレード・ワン 0x22EA）で絞った
//! `add_devices()` で済ませる。製品の選り分けは各製品が [`HidEntry`] を見て行う。

use std::ffi::CString;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use crate::error::{Error, Result};
use crate::trace::trace;

/// ビット・トレード・ワンの USB ベンダー ID
pub const VID: u16 = 0x22EA;
/// 全製品で共通の HID レポートの長さ（Report ID を除く）
pub const REPORT_LEN: usize = 64;

/// 64 バイトのレポートを送受信する口。実機（hidapi）とモックで差し替える。
pub trait Transport: Send {
    fn write_report(&mut self, data: &[u8; REPORT_LEN]) -> Result<()>;
    /// 受信できなければ（タイムアウト）`Ok(false)` を返す。
    fn read_report(&mut self, buf: &mut [u8; REPORT_LEN], timeout_ms: i32) -> Result<bool>;
}

/// 列挙で見つかった VID 0x22EA の HID インターフェース 1 つ分
#[derive(Debug, Clone)]
pub struct HidEntry {
    pub pid: u16,
    pub usage_page: u16,
    pub interface: i32,
    pub path: String,
}

pub struct HidHub {
    api: Mutex<Option<hidapi::HidApi>>,
}

/// プロセスで 1 つの HID コンテキスト
pub fn hub() -> &'static HidHub {
    static HUB: OnceLock<HidHub> = OnceLock::new();
    HUB.get_or_init(|| HidHub {
        api: Mutex::new(None),
    })
}

impl HidHub {
    fn new_api() -> Result<hidapi::HidApi> {
        let t = Instant::now();
        let api = hidapi::HidApi::new()?;
        trace("HidApi::new（全 HID 機器の列挙）", t);
        // macOS の hidapi は既定で排他的に開くので、メーカーのアプリと共存できるよう非排他にする
        #[cfg(target_os = "macos")]
        api.set_open_exclusive(false);
        Ok(api)
    }

    fn lock(&self) -> MutexGuard<'_, Option<hidapi::HidApi>> {
        self.api.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// VID 0x22EA の HID インターフェースをすべて列挙する。
    pub fn enumerate(&self) -> Result<Vec<HidEntry>> {
        let mut guard = self.lock();
        let api = match guard.as_mut() {
            // 作った直後は全機器の一覧がすでにある
            None => guard.insert(Self::new_api()?),
            Some(api) => {
                let t = Instant::now();
                api.reset_devices()?;
                api.add_devices(VID, 0)?;
                trace("列挙（VID 0x22EA のみ）", t);
                api
            }
        };
        Ok(api
            .device_list()
            .filter(|d| d.vendor_id() == VID)
            .map(|d| HidEntry {
                pid: d.product_id(),
                usage_page: d.usage_page(),
                interface: d.interface_number(),
                path: d.path().to_string_lossy().into_owned(),
            })
            .collect())
    }

    /// デバイスパスで開く。`label` はエラーメッセージに使う機器の名前。
    pub fn open(&self, path: &str, label: &str) -> Result<Box<dyn Transport>> {
        let mut guard = self.lock();
        let api = match guard.as_mut() {
            Some(api) => api,
            None => guard.insert(Self::new_api()?),
        };
        let t = Instant::now();
        let cpath = CString::new(path)
            .map_err(|_| Error::InvalidArgument("デバイスパスが不正です".into()))?;
        let dev = api
            .open_path(&cpath)
            .map_err(|e| Error::Communication(format!("{label} を開けませんでした: {e}")))?;
        trace("open_path", t);
        Ok(Box::new(HidTransport { dev }))
    }
}

struct HidTransport {
    dev: hidapi::HidDevice,
}

impl Transport for HidTransport {
    fn write_report(&mut self, data: &[u8; REPORT_LEN]) -> Result<()> {
        // Report ID なしのデバイスなので、先頭に 0x00 を付けて 65 バイトで書く
        let mut buf = [0u8; REPORT_LEN + 1];
        buf[1..].copy_from_slice(data);
        self.dev.write(&buf)?;
        Ok(())
    }

    fn read_report(&mut self, buf: &mut [u8; REPORT_LEN], timeout_ms: i32) -> Result<bool> {
        // hidapi は Report ID 0 を取り除いた 64 バイトを返す（Windows / hidraw / macOS）
        let n = self.dev.read_timeout(buf, timeout_ms)?;
        Ok(n > 0)
    }
}
