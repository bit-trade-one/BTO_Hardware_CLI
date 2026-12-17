//! 環境変数 `BTO_HARDWARE_DEBUG` があれば、処理ごとの所要時間などを stderr に出す。

use std::sync::OnceLock;
use std::time::Instant;

pub const ENV: &str = "BTO_HARDWARE_DEBUG";

pub fn debug_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os(ENV).is_some())
}

pub fn trace(what: &str, since: Instant) {
    if debug_on() {
        eprintln!("[debug] {what}: {} ms", since.elapsed().as_millis());
    }
}

pub fn trace_msg(msg: impl FnOnce() -> String) {
    if debug_on() {
        eprintln!("[debug] {}", msg());
    }
}
