//! メーカーの送信設定アプリが保存するリモコン信号のファイル（CSV）を読む。
//!
//! 形式（Form1.cs の `my_File_Save` / `my_File_Read` / `my_csv_to_array_buff` と同じ）:
//! - UTF-8（BOM 付き）、改行は CRLF。1 行が 1 つの記憶番号（スロット）で、最大 32 行
//! - `"メモ","周波数","組の数","0xXXXX","0xXXXX",...` の順。データは ON, OFF, ON, OFF... と 組の数 × 2 個
//! - すべてのフィールドが `"` で囲まれ、中の `"` は `""` になる。空のスロットは `"","0","0",`
//! - 起動時に読み込むファイル `usb_ir_remote_controller_advance.ini` も、「保存」ボタンで書き出す CSV も同じ形式

use std::path::Path;

use serde::Serialize;

use super::protocol::MAX_PAIRS;
use crate::error::{Error, Result};

/// スロットの数（メーカーアプリの `IR_DATA_REC_NUM`）
pub const SLOTS: usize = 32;
/// メーカーアプリで選べる周波数の範囲（Hz）
pub const FREQ_MIN: u32 = 25_000;
pub const FREQ_MAX: u32 = 50_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signal {
    /// 記憶番号（1 始まり。ファイルの行番号と同じ）
    pub slot: u8,
    /// メモ（アプリで付けた名前）
    pub name: String,
    /// キャリア周波数（Hz）
    pub freq: u16,
    /// ON / OFF の時間の組。単位はキャリアの周期（`freq` で割ると秒）
    pub pairs: Vec<(u16, u16)>,
}

/// 出力用の要約（JSON の形）
#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub slot: u8,
    pub name: String,
    pub freq: u16,
    pub pairs: usize,
    pub duration_ms: f64,
}

impl Signal {
    /// 信号の長さ（ミリ秒）
    pub fn duration_ms(&self) -> f64 {
        let cycles: u64 = self
            .pairs
            .iter()
            .map(|&(on, off)| u64::from(on) + u64::from(off))
            .sum();
        cycles as f64 * 1000.0 / f64::from(self.freq)
    }

    pub fn summary(&self) -> Summary {
        Summary {
            slot: self.slot,
            name: self.name.clone(),
            freq: self.freq,
            pairs: self.pairs.len(),
            duration_ms: (self.duration_ms() * 10.0).round() / 10.0,
        }
    }
}

pub fn display_name(name: &str) -> &str {
    if name.is_empty() {
        "（名前なし）"
    } else {
        name
    }
}

/// ファイルを読み、データのあるスロットだけを返す。
pub fn load(path: &Path) -> Result<Vec<Signal>> {
    let bytes = std::fs::read(path).map_err(|e| {
        Error::SignalFile(format!("信号ファイル {} を読めません: {e}", path.display()))
    })?;
    let text = String::from_utf8(bytes).map_err(|_| {
        Error::SignalFile(format!(
            "信号ファイル {} が UTF-8 ではありません",
            path.display()
        ))
    })?;
    parse(&text).map_err(|e| match e {
        Error::SignalFile(m) => Error::SignalFile(format!("{}: {m}", path.display())),
        e => e,
    })
}

pub fn parse(text: &str) -> Result<Vec<Signal>> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut out = Vec::new();
    for (i, line) in text.lines().take(SLOTS).enumerate() {
        let slot = i as u8 + 1;
        if let Some(sig) =
            parse_line(line, slot).map_err(|m| Error::SignalFile(format!("{slot} 行目: {m}")))?
        {
            out.push(sig);
        }
    }
    Ok(out)
}

/// 1 行を読む。空のスロットなら `None`。
fn parse_line(line: &str, slot: u8) -> std::result::Result<Option<Signal>, String> {
    let line = line.trim_matches(['\r', '\n']);
    if line.trim().is_empty() {
        return Ok(None);
    }
    let f = split_csv(line)?;
    if f.len() < 3 {
        return Err("フィールドが足りません（メモ, 周波数, 組の数 が必要です）".into());
    }
    let size: usize = f[2]
        .parse()
        .map_err(|_| format!("組の数が数字ではありません: {}", f[2]))?;
    if size == 0 {
        return Ok(None);
    }
    if size > MAX_PAIRS {
        return Err(format!("組の数 {size} が上限 {MAX_PAIRS} を超えています"));
    }
    let freq: u32 = f[1]
        .parse()
        .map_err(|_| format!("周波数が数字ではありません: {}", f[1]))?;
    if !(FREQ_MIN..=FREQ_MAX).contains(&freq) {
        return Err(format!(
            "周波数 {freq} Hz は範囲外です（{FREQ_MIN}〜{FREQ_MAX}）"
        ));
    }
    let values = &f[3..];
    if values.len() < size * 2 {
        return Err(format!(
            "データが {} 個しかありません（組の数 {size} × 2 = {} 個必要です）",
            values.len(),
            size * 2
        ));
    }
    let nums = values[..size * 2]
        .iter()
        .map(|v| {
            parse_hex(v).ok_or_else(|| format!("データが 16 ビットの 16 進数ではありません: {v}"))
        })
        .collect::<std::result::Result<Vec<u16>, String>>()?;
    Ok(Some(Signal {
        slot,
        name: f[0].clone(),
        freq: freq as u16,
        pairs: nums.chunks(2).map(|c| (c[0], c[1])).collect(),
    }))
}

/// `0x0050` / `0050` のどちらも受け付ける（C# の `Convert.ToUInt32(s, 16)` と同じ）
fn parse_hex(s: &str) -> Option<u16> {
    let h = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    if h.is_empty() {
        return None;
    }
    u16::from_str_radix(h, 16).ok()
}

/// CSV の 1 行をフィールドに分ける。`"` で囲まれたフィールドの `""` は `"` に戻す。前後の空白は取る。
fn split_csv(line: &str) -> std::result::Result<Vec<String>, String> {
    if !line.matches('"').count().is_multiple_of(2) {
        return Err("\" の数が合いません".into());
    }
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(std::mem::take(&mut cur).trim().to_string()),
            c => cur.push(c),
        }
    }
    fields.push(cur.trim().to_string());
    Ok(fields)
}

/// 信号を記憶番号（数字だけなら 1〜32）かメモの名前で探す。
pub fn find<'a>(signals: &'a [Signal], key: &str) -> Result<&'a Signal> {
    let key = key.trim();
    if key.is_empty() {
        return Err(Error::InvalidArgument("信号の指定が空です".into()));
    }
    if key.bytes().all(|b| b.is_ascii_digit()) {
        let n: usize = key.parse().unwrap_or(0);
        if n == 0 || n > SLOTS {
            return Err(Error::InvalidArgument(format!(
                "記憶番号は 1〜{SLOTS} で指定してください: {key}"
            )));
        }
        return signals
            .iter()
            .find(|s| usize::from(s.slot) == n)
            .ok_or_else(|| Error::SignalNotFound(format!("記憶番号 {n} には信号がありません")));
    }
    let found: Vec<&Signal> = signals.iter().filter(|s| s.name == key).collect();
    match found.as_slice() {
        [one] => Ok(one),
        [] => Err(Error::SignalNotFound(format!(
            "「{key}」という名前の信号はありません（記憶番号か、signals で表示される名前で指定してください）"
        ))),
        many => Err(Error::InvalidArgument(format!(
            "「{key}」という名前の信号が複数あります。記憶番号で指定してください: {}",
            many.iter()
                .map(|s| s.slot.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\u{FEFF}\"照明\",\"38000\",\"2\",\"0x0157\",\"0x00AA\",\"0x0017\",\"0x0619\"\r\n\
                          \"\",\"0\",\"0\",\r\n\
                          \"say \"\"hi\"\"\",\"40000\",\"1\",\"0x0010\",\"0x0020\"\r\n";

    #[test]
    fn parse_official_format() {
        let s = parse(SAMPLE).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].slot, 1);
        assert_eq!(s[0].name, "照明");
        assert_eq!(s[0].freq, 38000);
        assert_eq!(s[0].pairs, vec![(0x0157, 0x00AA), (0x0017, 0x0619)]);
        // 空のスロットは飛ばすが、行番号はそのまま記憶番号になる
        assert_eq!(s[1].slot, 3);
        assert_eq!(s[1].name, "say \"hi\"");
    }

    #[test]
    fn duration() {
        let s = parse(SAMPLE).unwrap();
        // (0x157 + 0xAA + 0x17 + 0x619) / 38000 = 2097 / 38000 s
        assert!((s[0].duration_ms() - 55.18).abs() < 0.01);
        assert_eq!(s[0].summary().duration_ms, 55.2);
    }

    #[test]
    fn user_file_if_present() {
        // 実際にアプリで保存したファイル（リポジトリには入れていない）があれば、読めることだけを確かめる
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("transmit_data.csv");
        if p.exists() {
            load(&p).unwrap();
        }
    }

    #[test]
    fn errors() {
        assert!(parse("\"a\",\"38000\",\"2\",\"0x1\",\"0x2\",\"0x3\"").is_err()); // データ不足
        assert!(parse("\"a\",\"1000\",\"1\",\"0x1\",\"0x2\"").is_err()); // 周波数
        assert!(parse("\"a\",\"38000\",\"1\",\"0x1\",\"0xZZ\"").is_err()); // 16 進数でない
        assert!(parse("\"a\",\"38000\",\"1\",\"0x1\",\"0x10000\"").is_err()); // 16 ビットを超える
        assert!(parse("\"a,\"38000\",\"1\"").is_err()); // " が合わない
        assert!(parse("\"a\",\"38000\",\"2401\"").is_err()); // 上限
        let e = parse("\"\",\"0\",\"0\",\r\n\"a\",\"x\",\"1\",\"0x1\",\"0x2\"").unwrap_err();
        assert!(e.to_string().starts_with("2 行目"), "{e}");
        // 空行や空のファイルはエラーにしない
        assert!(parse("").unwrap().is_empty());
        assert!(parse("\r\n\r\n").unwrap().is_empty());
    }

    #[test]
    fn lookup() {
        let s = parse(SAMPLE).unwrap();
        assert_eq!(find(&s, "1").unwrap().name, "照明");
        assert_eq!(find(&s, " 照明 ").unwrap().slot, 1);
        assert_eq!(find(&s, "03").unwrap().slot, 3);
        assert!(matches!(find(&s, "2"), Err(Error::SignalNotFound(_))));
        assert!(matches!(find(&s, "33"), Err(Error::InvalidArgument(_))));
        assert!(matches!(find(&s, "0"), Err(Error::InvalidArgument(_))));
        assert!(matches!(find(&s, "テレビ"), Err(Error::SignalNotFound(_))));
        let dup =
            parse("\"x\",\"38000\",\"1\",\"0x1\",\"0x2\"\n\"x\",\"38000\",\"1\",\"0x1\",\"0x2\"")
                .unwrap();
        assert!(matches!(find(&dup, "x"), Err(Error::InvalidArgument(_))));
    }
}
