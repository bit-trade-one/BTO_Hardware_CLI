# BTO Hardware MCP（bto_hardware）

ビット・トレード・ワンの USB 機器を、コマンドラインと AI エージェント（MCP）から操作するツールです。製品ごとに分かれていた `bto_adubru`（リレー基板）と `bto_adir01p`（赤外線リモコン）を 1 つにまとめました。

- **1 つの実行ファイル**で全製品を扱います（`bto_hardware <製品> <操作>`）
- **1 つの MCP サーバー**（stdio / Streamable HTTP）で全製品のツールを公開します。HTTP の認証トークンもサーバーで 1 つです
- ドライバのインストールは不要です（USB HID）
- Windows / Linux / macOS に対応しています（Linux / macOS は未検証）

| 製品 | サブコマンド（別名） | MCP ツール |
|---|---|---|
| [ADUBRU 汎用USB接続リレー制御基板](https://bit-trade-one.co.jp/adubru/)（ADUBRU5 / ADUBRU9） | `adubru`（`relay`） | `adubru_*` |
| [ADIR01P USB赤外線リモコンアドバンス](https://github.com/bit-trade-one/ADIR01P-USB_IR_Remote_Controller_Advance)（記憶した信号の送信） | `adir01p`（`ir`） | `adir01p_*` |

## 使い方

```sh
bto_hardware list                     # 接続中の機器を全製品について表示
bto_hardware version                  # ツールと、全機器のファームウェアのバージョン

bto_hardware adubru on 1 3            # ADUBRU の CH1 と CH3 を ON
bto_hardware relay status             # 別名でもよい
bto_hardware adir01p send 照明明るく -s signals.csv   # ADIR01P で記憶した信号を送信
bto_hardware ir signals -s signals.csv               # 別名でもよい

bto_hardware mcp                      # MCP サーバー（stdio）として起動
bto_hardware <製品> --help            # 製品ごとの操作の一覧
```

### 共通オプション

| オプション | 内容 |
|---|---|
| `--json` | 結果を JSON で出力する |
| `--timeout <ms>` | 応答のタイムアウト（既定 1000） |
| `-q, --quiet` | 成功したときは何も出力しない |

製品ごとのオプション（`-d, --device` など）は、製品のサブコマンドの後ろに書きます。オプションはサブコマンドの前後どちらに置いても構いません。

### JSON 出力とエラー

`--json` のときは、エラーも標準出力に `{"error":{"code":"DEVICE_NOT_FOUND","message":"..."}}` の形で出します。

エラーコード: `DEVICE_NOT_FOUND` / `AMBIGUOUS_DEVICE` / `INVALID_ARGUMENT` / `SIGNAL_NOT_FOUND` / `SIGNAL_FILE_ERROR` / `DEVICE_REJECTED` / `TIMEOUT` / `COMMUNICATION_ERROR` / `INTERRUPTED`

`bto_hardware list --json` の各行には、製品を表す `"product"`（`adubru` / `adir01p`）が付きます。

### 終了コード

| コード | 意味 |
|---|---|
| 0 | 成功 |
| 1 | 対象の機器が見つからない |
| 2 | 引数エラー（範囲外の指定、信号が見つからない、信号ファイルが読めない、対象の機器があいまい、など） |
| 3 | 機器がコマンドを受け付けなかった |
| 4 | 通信エラー（タイムアウト、デバイスを開けない、など） |
| 130 | Ctrl+C で中断された（`adubru pulse` はチャンネルを OFF に戻してある。`adir01p send` は送信中の信号を最後まで送ってある） |

## ADUBRU（リレー基板）: `bto_hardware adubru` / `relay`

```sh
bto_hardware adubru list                  # 接続中の基板を表示
bto_hardware adubru status                # 全チャンネルの状態
bto_hardware adubru on 1 3                # CH1 と CH3 を ON
bto_hardware adubru off all               # 全チャンネル OFF
bto_hardware adubru set 1=on 2=off        # まとめて設定（同時に切り替わる）
bto_hardware adubru set --bits 10100      # CH1 から順に 0/1 で全チャンネルを指定
bto_hardware adubru toggle 2              # 反転
bto_hardware adubru pulse 1 --ms 500      # 500 ms だけ ON にして OFF に戻す（最大 120000 ms）
bto_hardware adubru pulse 1 3 --ms 100    # CH1 と CH3 を同時にパルス
bto_hardware adubru reset                 # 全チャンネル OFF（初期状態）
bto_hardware adubru probe                 # つながっているか（終了コード 0 / 1）
bto_hardware adubru version               # ツールと基板ファームのバージョン
```

- チャンネル番号は 1 始まりです（ADUBRU5 は 1〜5、ADUBRU9 は 1〜9）
- 状態を変えるコマンドは、変えたあとに基板から読み直した状態を表示します
- 基板の電源が切れる（USB を抜く）と、全チャンネル OFF に戻ります
- `-d, --device <指定>`: 対象の基板。`5` / `9`（機種）、`5:2`（機種:台番号）、またはデバイスパス。環境変数 `BTO_HARDWARE_ADUBRU_DEVICE` でも指定できます。基板が 1 台だけなら省略できます。2 台以上つながっているときに省略すると、候補を表示して終了コード 2 で終わります

```sh
$ bto_hardware adubru status --json
{"channels":[{"ch":1,"state":"on"},{"ch":2,"state":"off"},...],"device":{"firmware":"0.0.1","id":1,"model":"ADUBRU5","path":"...","pid":"0x005E"}}
```

### 複数台をつなぐ

同じ機種を 2 台以上つなぐには、基板のファームウェアを複数台接続用に書き換える必要があります（[メーカーの手順](https://github.com/bit-trade-one/ADUBRU-RelayControll/tree/master/MultipleConnections)）。書き換えた基板は台番号で指定します。

```sh
bto_hardware adubru list
bto_hardware adubru on 1 -d 5:2      # ADUBRU5 の 2 台目
```

ADUBRU5 と ADUBRU9 を 1 台ずつなら、書き換えなしで同時に使えます（`-d 5` / `-d 9`）。

## ADIR01P（赤外線リモコン）: `bto_hardware adir01p` / `ir`

信号の学習（記憶）は、メーカーの送信設定アプリで行います。このツールは、アプリが保存したファイルから信号を読んで送信するだけです（学習・受信の機能はありません）。

1. メーカーの送信設定アプリ（`App/ADIR01P_Trns_CT_v12.zip`）で、リモコンの信号を記憶させます。名前（メモ）も付けておくと、名前で送信できます
2. アプリの「保存」ボタンで CSV ファイルに保存します。アプリを閉じたときに自動で保存される `usb_ir_remote_controller_advance.ini`（アプリのフォルダにある）も同じ形式なので、そのまま使えます

```sh
bto_hardware adir01p list                               # 接続中の基板を表示
bto_hardware adir01p signals -s signals.csv             # 記憶されている信号を表示
bto_hardware adir01p send 1 -s signals.csv              # 記憶番号 1 の信号を送信
bto_hardware adir01p send 照明明るく -s signals.csv      # 名前で送信
bto_hardware adir01p send 照明明るく --repeat 3 --gap 300 -s signals.csv   # 3 回、300 ms 間隔で
bto_hardware adir01p send テレビ電源 照明オン・オフ -s signals.csv          # 順に送信
bto_hardware adir01p version                            # ツールと基板ファームのバージョン
```

```
$ bto_hardware adir01p signals -s signals.csv
 1  照明オン・オフ  38 kHz  43 組  265.9 ms
 2  照明明るく  38 kHz  43 組  263.9 ms
 3  照明暗く  38 kHz  43 組  263.9 ms
```

- 信号は記憶番号（1〜32。ファイルの行番号）か、アプリで付けた名前で指定します。数字だけの指定は記憶番号とみなします
- `send` は、基板が送信を終えるまで待ってから終わります。電源ボタンのように送るたびに切り替わる信号は、`--repeat` の回数に気をつけてください
- `send` を Ctrl+C で止めると、送信中の信号は最後まで送り、次の信号を送らずに終わります（終了コード 130）
- `-s, --signals <FILE>`: 信号ファイル。環境変数 `BTO_HARDWARE_ADIR01P_SIGNALS` でも指定できます
- `-d, --device <パス>`: 対象の基板のデバイスパス（`list` で表示されるもの）。環境変数 `BTO_HARDWARE_ADIR01P_DEVICE` でも指定できます。基板にはシリアル番号がないので、2 台以上つなぐときはデバイスパスで指定します
- メーカーの送信設定アプリと同時に使うと、応答が混ざることがあります（どちらかを閉じてください）

## AI エージェントから使う（MCP）

`bto_hardware mcp` で、全製品のツールを持つ MCP サーバー（stdio）として動きます（`--http` を付けると Streamable HTTP。後述）。Claude Code に登録する例:

```sh
claude mcp add bto-hardware -- bto_hardware mcp --adir01p-signals /path/to/signals.csv
```

設定ファイルに書く場合:

```json
{
  "mcpServers": {
    "bto-hardware": {
      "command": "bto_hardware",
      "args": ["mcp", "--adir01p-signals", "/path/to/signals.csv"]
    }
  }
}
```

| ツール | 内容 |
|---|---|
| `list_devices` | 接続中の機器の一覧（全製品。各行の `product` が製品を表す。`{"product": "adubru"}` で絞り込める。別名 `relay` / `ir` も使える） |
| `adubru_get_state` | リレーの全チャンネルの状態 |
| `adubru_set_relays` | 指定チャンネルを ON / OFF（例: `{"channels":[{"ch":1,"state":"on"}]}`） |
| `adubru_pulse_relay` | 指定時間だけ ON にして OFF に戻す（例: `{"channels":[1,3],"ms":100}`）。`"wait": false` を付けるとすぐに応答を返し、裏で OFF に戻す |
| `adubru_reset` | 全チャンネル OFF |
| `adir01p_list_signals` | 送信できる信号の一覧（記憶番号、名前、周波数、長さ）。信号ファイルは呼ぶたびに読み直す |
| `adir01p_send_signal` | 信号を送信する（例: `{"signal": "照明明るく"}` / `{"signal": 2, "repeat": 3}`） |

書き込み系のツールは既定で使えます。制限したいときは次のオプションを付けます。

| オプション | 内容 |
|---|---|
| `--products adubru,adir01p` | 公開する製品を限る（省略すると全製品。別名 `relay` / `ir` も使える） |
| `--read-only` | 全製品で、読み取り系のツール（`list_devices` / `adubru_get_state` / `adir01p_list_signals`）だけを公開する |
| `--adubru-device <指定>` | ADUBRU: ツールで `device` を省略したときの対象（環境変数 `BTO_HARDWARE_ADUBRU_DEVICE`） |
| `--adubru-allow-channels 1,2` | ADUBRU: 操作できるチャンネルを制限する（`adubru_reset` もこのチャンネルだけを OFF にする） |
| `--adir01p-device <パス>` | ADIR01P: ツールで `device` を省略したときの対象（環境変数 `BTO_HARDWARE_ADIR01P_DEVICE`） |
| `--adir01p-signals <FILE>` | ADIR01P: 信号ファイル（環境変数 `BTO_HARDWARE_ADIR01P_SIGNALS`） |
| `--adir01p-allow-signals 1,照明明るく` | ADIR01P: 送信できる信号を制限する（記憶番号か名前）。`adir01p_list_signals` の結果に `allowed` が付く |

- 同じ製品への操作は 1 つずつ順に実行します（`adubru_pulse_relay` の実行中は、ほかの `adubru_*` が待たされる）。別の製品の操作は待たされません。ただし、製品を絞らない `list_devices` は全製品を順に調べるので、パルスが終わるまで待たされます（`{"product": "adir01p"}` のように絞れば待たされません）
- 機器はツール呼び出しのたびに開いて閉じるので、サーバーを動かしたままでも CLI やメーカーのアプリから操作できます

### Streamable HTTP で使う（ChatGPT / Claude の Web 版から）

`--http` を付けると、stdio の代わりに Streamable HTTP で待ち受けます。ngrok などのトンネルで公開すれば、ChatGPT や Claude の Web 版からコネクタとして使えます。手順の詳細は [docs/ngrok.md](docs/ngrok.md) を参照してください。

```sh
# トークン（16 文字以上、英数字と - . _ ~）は推測されにくいものにする。全製品で 1 つ
export BTO_HARDWARE_TOKEN=$(openssl rand -hex 24)
bto_hardware mcp --http 8080 --allowed-host xxxx.ngrok-free.dev --adir01p-signals signals.csv

# 別の端末で
ngrok http 8080 --url https://xxxx.ngrok-free.dev
```

PowerShell では、トークンを次のように作れます。

```powershell
$env:BTO_HARDWARE_TOKEN = [guid]::NewGuid().ToString('N')
```

エンドポイントは 2 つあり、どちらも同じサーバー（全製品）につながります。

| URL | 認証 | 向いているクライアント |
|---|---|---|
| `https://xxxx.ngrok-free.dev/mcp/<トークン>` | URL に含まれるトークン | ChatGPT（コネクタの認証は「なし」にする）。Claude でも使える |
| `https://xxxx.ngrok-free.dev/mcp` | `Authorization: Bearer <トークン>` | Claude（コネクタのリクエストヘッダーに設定する）、Claude Code など |

- Claude Code からなら `claude mcp add --transport http bto-hardware https://xxxx.ngrok-free.dev/mcp --header "Authorization: Bearer <トークン>"` で登録できます
- `--http` には `8080`（127.0.0.1 で待ち受ける）か `127.0.0.1:8080` のようなアドレスを指定します
- トークンは `--token` か環境変数 `BTO_HARDWARE_TOKEN` で指定します。指定がないと起動しません。認証なしで動かすときは `--no-auth` を付けます（インターネットに公開するときは使わないでください）
- `--allowed-host`: DNS リバインディング対策として、既定では Host ヘッダーが `localhost` / `127.0.0.1` / `::1` のリクエストしか受け付けません。ngrok は公開ドメインを Host のまま転送するので、そのドメインを指定します（カンマ区切りで複数可。`*` なら Host を調べません）
- トークン付きの URL を知っている人は誰でも、全製品を操作できます。URL やトークンを共有しないでください。漏れたらトークンを変えて、コネクタを登録し直してください。`--products`、`--read-only`、`--adubru-allow-channels`、`--adir01p-allow-signals` との併用をおすすめします
- セッションは持ちません（リクエストごとに JSON で応答します）。サーバーを再起動しても、クライアントはそのまま使い続けられます
- 応答が返るまで接続は無言になるので、長い `adubru_pulse_relay`（`ms` は最大 120 秒）や回数の多い `adir01p_send_signal` は、プロキシやクライアントのタイムアウトにかかることがあります。HTTP 経由では、パルスを短くするか `"wait": false` を使ってください

## 旧コマンドからの移行

| 旧 | 新 |
|---|---|
| `bto_adubru <操作> ...` | `bto_hardware adubru <操作> ...`（`relay` でもよい） |
| `bto_adir01p <操作> ...` | `bto_hardware adir01p <操作> ...`（`ir` でもよい） |
| `bto_adubru mcp` と `bto_adir01p mcp` の 2 つのサーバー | `bto_hardware mcp` の 1 つのサーバー |
| `bto_adubru mcp --allow-channels 1,2` | `bto_hardware mcp --adubru-allow-channels 1,2` |
| `bto_adir01p mcp -s FILE --allow-signals 1` | `bto_hardware mcp --adir01p-signals FILE --adir01p-allow-signals 1` |
| `bto_adubru mcp -d 5:2` | `bto_hardware mcp --adubru-device 5:2` |
| `bto_adir01p mcp -d PATH` | `bto_hardware mcp --adir01p-device PATH` |
| ツール `get_state` / `set_relays` / `pulse_relay` / `reset` | `adubru_get_state` / `adubru_set_relays` / `adubru_pulse_relay` / `adubru_reset` |
| ツール `list_signals` / `send_signal` | `adir01p_list_signals` / `adir01p_send_signal` |
| ツール `list_devices`（製品ごと） | `list_devices`（全製品。`product` で絞り込める） |
| `BTO_ADUBRU_TOKEN` / `BTO_ADIR01P_TOKEN` | `BTO_HARDWARE_TOKEN`（1 つ） |
| `BTO_ADUBRU_DEVICE` | `BTO_HARDWARE_ADUBRU_DEVICE` |
| `BTO_ADIR01P_DEVICE` / `BTO_ADIR01P_SIGNALS` | `BTO_HARDWARE_ADIR01P_DEVICE` / `BTO_HARDWARE_ADIR01P_SIGNALS` |
| `BTO_ADUBRU_DEBUG` / `BTO_ADIR01P_DEBUG` | `BTO_HARDWARE_DEBUG` |
| `BTO_ADUBRU_MOCK` / `BTO_ADIR01P_MOCK` | `BTO_HARDWARE_ADUBRU_MOCK` / `BTO_HARDWARE_ADIR01P_MOCK` |
| `udev/70-bto-adubru.rules` / `udev/70-bto-adir01p.rules` | `udev/70-bto-hardware.rules`（両製品の PID を含む） |

製品ごとの操作・出力・終了コードは、旧コマンドと同じです。

## インストール

### Windows（ビルド済みのファイル）

[Releases](https://github.com/bit-trade-one/BTO_Hardware_CLI/releases) から `bto_hardware-<バージョン>-windows-x86_64.zip` をダウンロードして展開し、`bto_hardware.exe` を好きな場所に置きます（環境変数 `PATH` の通ったフォルダに置くと、`bto_hardware` だけで実行できます）。Windows 10 / 11（64 ビット）で動きます。Visual C++ ランタイムなどのインストールは不要です。

### ソースからビルドする（Linux / macOS など）

[Rust](https://www.rust-lang.org/) 1.88 以降が必要です。

```sh
cargo build --release
# target/release/bto_hardware(.exe) ができる
```

Windows では、`.cargo/config.toml` の設定で C ランタイムを静的リンクします（配布用のファイルが Visual C++ ランタイムなしで動くようにするため）。

### Linux

- ビルドには `libudev-dev`（Debian / Ubuntu / Raspberry Pi OS）が必要です
  ```sh
  sudo apt install libudev-dev pkg-config
  ```
- root なしで使うには、udev ルールを入れて機器をつなぎ直します（旧ツールのルールを入れていた場合は、それを消してから入れてください）
  ```sh
  sudo cp udev/70-bto-hardware.rules /etc/udev/rules.d/
  sudo udevadm control --reload-rules && sudo udevadm trigger
  ```

## 応答時間について

- Windows では、1 回のコマンドに 0.5〜1 秒ほどかかることがあります。機器との通信そのものは数ミリ秒です。時間がかかるのは、使っている HID ライブラリ（hidapi）が起動時に PC 上の全 HID 機器を列挙するためで、つないでいる HID 機器（キーボード、マウス、レシーバーなど）が多いほど長くなります
- MCP モードでは全機器を列挙するのは起動直後の 1 回だけです（全製品で共有します）。2 回目以降のツール呼び出しは、ビット・トレード・ワンの機器だけを列挙し直すので速く終わります
- 環境変数 `BTO_HARDWARE_DEBUG=1` を付けると、処理ごとの所要時間を標準エラー出力に表示します

## 開発

```sh
cargo test
```

実機がなくても、モックの機器で動かせます（テスト用）。

```sh
BTO_HARDWARE_ADUBRU_MOCK=5,9:2 BTO_HARDWARE_ADIR01P_MOCK=1 bto_hardware list
BTO_HARDWARE_ADIR01P_MOCK=1 bto_hardware adir01p send 1 -s tests/fixtures/signals.csv
```

- `BTO_HARDWARE_ADUBRU_MOCK`: 機種[:台番号] をカンマ区切りで並べる（例: `5,9:2`）
- `BTO_HARDWARE_ADIR01P_MOCK`: 台数（例: `1`）
- どれか 1 つでもモックの環境変数があると、**全製品がモックになります**。指定のない製品は 0 台です（テスト中に実機のリレーなどが動かないようにするため）
- モックの状態はプロセスの中だけで保たれます（CLI では 1 回の実行ごとに初期状態から始まります）

### 製品を足すには

1. `src/products/<id>/` を作り、`Product` と `ProductServer`（`src/products/mod.rs`）を実装する（protocol / device / ops / mock / cli / mcp）。既存の `adubru` / `adir01p` が手本になります
2. `src/products/mod.rs` の `PRODUCTS` に 1 行足す
3. `udev/70-bto-hardware.rules` に PID を足す
4. README に製品の節を足し、`tests/<id>.rs` を足す

`src/cli.rs`、`src/mcp/`、`src/hid.rs` は直さなくて構いません。CLI のサブコマンド、`mcp` の製品別フラグ、MCP のツール一覧、`list_devices` には、`PRODUCTS` に足すだけで出るようになります。

製品を足すときに守ること:

- 実機とモックの切り替えは、必ず `crate::products::mock_mode()` で判断する（`adubru/ops.rs` の `backend_from_env` と同じ形）。製品ごとの環境変数だけを見ると、ほかの製品のテスト中に、その製品の実機に触ってしまう
- モックの環境変数は `BTO_HARDWARE_<ID>_MOCK` という名前にする（`mock_mode()` は `BTO_HARDWARE_*_MOCK` を探す）
- 実機の列挙と open は、`crate::hid::hub()` を通す（`HidApi` を自分で作らない。1 プロセスに 1 つしか作れない）
- `src/hid.rs` は、ビット・トレード・ワンの VID（0x22EA）と、Report ID なしの 64 バイトのレポートを前提にしている。これに合わない製品を足すときは、`hid.rs` も直す

## ライセンス

ADL（Assembly Desk License）。[LICENSE](LICENSE) を参照してください。
