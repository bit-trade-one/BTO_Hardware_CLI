# MCP サーバーを ngrok でインターネットに公開する

`bto_hardware` の MCP サーバーを Streamable HTTP で起動し、ngrok で公開する手順です。公開すると、ChatGPT や Claude の Web 版から、つないでいるビット・トレード・ワンの機器（ADUBRU のリレー、ADIR01P の赤外線リモコンなど）を操作できます。

**1 つの URL と 1 つのトークンで、全製品を操作できます。** 製品ごとにサーバーを分けたり、トークンを作り分けたりする必要はありません。

> [!WARNING]
> 公開すると、URL とトークンを知っている人は誰でも、インターネット越しにリレーを操作したり、家電のリモコン信号を送信したりできます。リレーの先に AC100V などの負荷がつながっているときは、特に注意してください。
>
> - トークンを人に渡したり、チャットやチケットに貼ったりしないでください
> - 操作してよいものだけを許可してください
>   - `--adubru-allow-channels`: 操作してよいリレーのチャンネル
>   - `--adir01p-allow-signals`: 送ってよい信号。エアコンの電源など、勝手に動くと困るものは外します
> - 使わない製品は `--products` で外してください
> - 使い終わったら、トンネルとサーバーを止めてください

コマンドは Windows の PowerShell で書いています。Linux / macOS の場合は、末尾の「[Linux / macOS の場合](#linux--macos-の場合)」を参照してください。

## 全体の構成

```
ChatGPT / Claude（Web）
        │ HTTPS
        ▼
https://xxxx.ngrok-free.dev ──(ngrok のトンネル)──▶ 127.0.0.1:8080
                                                      bto_hardware mcp --http 8080
                                                         │ USB          │ USB
                                                         ▼              ▼
                                                      ADUBRU        ADIR01P ～～▶ 家電
```

サーバーは `127.0.0.1` だけで待ち受けます。インターネットとのあいだは ngrok がつなぎます。

## 1. 準備（初回だけ）

1. `bto_hardware` をビルドします（`cargo build --release`。詳しくは [README](../README.md#インストール)）。
2. ADIR01P を使う場合は、メーカーの送信設定アプリで信号を記憶させ、CSV に保存しておきます（例: `C:\ir\signals.csv`）。
3. ngrok をインストールし、アカウントの authtoken を登録します。authtoken は ngrok のダッシュボードで確認できます。
   ```powershell
   winget install ngrok.ngrok
   ngrok config add-authtoken <ngrok の authtoken>
   ```
4. ngrok のダッシュボードの **Domains** で、自分のドメインを確かめておきます。無料プランでも、固定のドメイン（`xxxx.ngrok-free.dev`）が 1 つ割り当てられます。以下の `xxxx.ngrok-free.dev` は、このドメインに読み替えてください。
5. 機器を USB でつなぎ、認識されているかを確かめます。
   ```powershell
   bto_hardware list
   bto_hardware adir01p signals -s C:\ir\signals.csv   # ADIR01P を使う場合
   ```

## 2. トークンを作る

MCP サーバーの認証に使うトークンを作ります。全製品で共通のトークン 1 つです。条件は、16 文字以上で、使える文字が英数字と `- . _ ~` だけであることです。

```powershell
$env:BTO_HARDWARE_TOKEN = [guid]::NewGuid().ToString('N') + [guid]::NewGuid().ToString('N')
$env:BTO_HARDWARE_TOKEN   # 表示されたトークンをパスワード管理ツールなどに控える
```

トークンはコネクタの登録に使います。次回以降も同じトークンを設定して起動すれば、コネクタを登録し直さずに使えます。

## 3. MCP サーバーを起動する

手順 2 と同じ PowerShell で起動します。環境変数はそのウィンドウの中でしか有効ではないためです。

```powershell
bto_hardware mcp --http 8080 --allowed-host xxxx.ngrok-free.dev `
  --adubru-allow-channels 1,2 `
  --adir01p-signals C:\ir\signals.csv --adir01p-allow-signals 照明明るく,照明暗く
```

次のように表示されれば起動しています。トークンは表示されません。

```
MCP サーバー（Streamable HTTP）: http://127.0.0.1:8080/mcp で待ち受けています
  認証: Authorization: Bearer <トークン> を付けて /mcp に送るか、/mcp/<トークン> に送ってください
```

| オプション | 内容 |
|---|---|
| `--http 8080` | `127.0.0.1:8080` で待ち受ける |
| `--allowed-host xxxx.ngrok-free.dev` | ngrok から届くリクエストを受け付ける。ngrok は公開ドメインを Host ヘッダーのまま転送しますが、サーバーは既定で `localhost` などの Host しか受け付けません（DNS リバインディング対策）。指定しないと 403 になります |
| `--products adubru` | 公開する製品を限る（省略すると全製品）。別名（`relay` / `ir`）も使えます |
| `--read-only` | 全製品で、読み取り系のツール（一覧と状態）だけを公開する（必要なら付ける） |
| `--adubru-allow-channels 1,2` | ADUBRU: 操作できるチャンネルを制限する（1 始まり）。ブザーなど、勝手に動くと困るチャンネルは外す |
| `--adir01p-signals C:\ir\signals.csv` | ADIR01P: 信号ファイル。ツールを呼ぶたびに読み直すので、サーバーを動かしたままアプリで記憶し直しても反映されます |
| `--adir01p-allow-signals 照明明るく,照明暗く` | ADIR01P: 送信できる信号を制限する（記憶番号か名前） |

## 4. ngrok を起動する

別の PowerShell を開いて、トンネルを張ります。

```powershell
ngrok http 8080 --url https://xxxx.ngrok-free.dev
```

`--url` を省略しても、無料プランでは割り当てられたドメインが使われます。公開 URL は ngrok の画面に `Forwarding` として表示されます。次のコマンドでも確かめられます。

```powershell
(Invoke-RestMethod http://127.0.0.1:4040/api/tunnels).tunnels.public_url
```

## 5. 公開 URL で動作を確かめる

手順 2 の PowerShell（トークンの環境変数があるほう）で実行します。

```powershell
$T = $env:BTO_HARDWARE_TOKEN
$B = "https://xxxx.ngrok-free.dev"

# トークンなしなら 401 になる
curl.exe -s -o NUL -w "%{http_code}`n" -X POST "$B/mcp"

# 接続中の機器の一覧を読む（リレーも赤外線も動かない）
$h = @{ Accept = 'application/json, text/event-stream'; 'MCP-Protocol-Version' = '2025-06-18' }
$body = '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_devices","arguments":{}}}'
(Invoke-RestMethod -Method Post -Uri "$B/mcp/$T" -ContentType 'application/json' -Headers $h -Body $body).result.structuredContent.devices
```

`401` と、つないでいる機器の一覧（`product` が `adubru` / `adir01p` の行）が表示されれば準備完了です。

## 6. コネクタを登録する

エンドポイントは 2 つあり、どちらも同じサーバー（全製品）につながります。

| URL | 認証のしかた |
|---|---|
| `https://xxxx.ngrok-free.dev/mcp/<トークン>` | URL にトークンを含める |
| `https://xxxx.ngrok-free.dev/mcp` | `Authorization: Bearer <トークン>` ヘッダーを付ける |

### ChatGPT

ChatGPT のコネクタはヘッダーを設定できないので、URL にトークンを含めるほうを使います。

1. 設定で開発者モードを有効にし、MCP サーバーのコネクタ（アプリ）を追加します。
2. URL に `https://xxxx.ngrok-free.dev/mcp/<トークン>` を入れます。
3. 認証は「なし」（No authentication）を選びます。

ChatGPT はプランによって、書き込み系のツール（リレーの操作、信号の送信）が使えないことがあります。

### Claude

1. 設定の「コネクタ」で、カスタムコネクタを追加します。
2. 次のどちらかで設定します。
   - URL に `https://xxxx.ngrok-free.dev/mcp` を入れ、リクエストヘッダーに `Authorization: Bearer <トークン>` を設定する
   - URL に `https://xxxx.ngrok-free.dev/mcp/<トークン>` を入れ、ヘッダーは設定しない

Claude のコネクタは、追加したあとで認証の設定を変えられません。変えるときは削除して追加し直してください。

### Claude Code

```powershell
claude mcp add --transport http bto-hardware https://xxxx.ngrok-free.dev/mcp --header "Authorization: Bearer <トークン>"
```

同じ PC で使うだけなら、ngrok を通さずに `http://127.0.0.1:8080/mcp` を登録しても構いません（stdio の `bto_hardware mcp` でも使えます）。

## 7. 止める

使い終わったら、ngrok とサーバーの両方のウィンドウで Ctrl+C を押します。

- リレーの状態は、サーバーを止めてもそのまま残ります。全 OFF にするには、止める前に `adubru_reset` ツールを呼ぶか、止めたあとで `bto_hardware adubru reset` を実行します
- `"wait": false` のパルスで OFF に戻る前にサーバーを止めると、そのチャンネルは ON のまま残ります

## 注意点

- **トークンが漏れたとき**: すぐにサーバーを止めてください。新しいトークンで起動し直し、コネクタを登録し直します。トークンは全製品で共通なので、漏れると全製品が操作できてしまいます。
- **ngrok の通信記録**: ngrok のインスペクタ（`http://127.0.0.1:4040`）には、トークンを含む URL やヘッダーがそのまま記録されます。画面を共有するときは気をつけてください。記録を残したくないときは、`ngrok http 8080 --inspect=false` で起動します。
- **時間のかかるツール**: 次のツールは、終わるまで応答しません。応答までのあいだは接続が無言になるので、プロキシやクライアントのタイムアウトにかかることがあります。
  - `adubru_pulse_relay`: 既定では、OFF に戻るまで応答しません（`ms` は最大 120 秒）。HTTP 経由では、短い `ms` にするか `"wait": false` を使ってください
  - `adir01p_send_signal`: 送信が終わってから応答します。`repeat`（最大 20）と `gap_ms`（最大 10 秒）を大きくすると時間がかかります
- **再起動**: サーバーはセッションを持ちません。同じトークンで起動し直せば、コネクタはそのまま使えます。
- **同時接続**: 複数のクライアントから同時につないでも、同じ製品への操作は 1 つずつ順に実行されます。別の製品の操作は待たされません（ADUBRU のパルスの最中でも、ADIR01P の送信はすぐに始まります）。ただし、製品を絞らない `list_devices` は全製品を順に調べるので、パルスが終わるまで待たされます（`{"product": "adir01p"}` のように絞れば待たされません）。

## うまくいかないとき

| 症状 | 原因と対処 |
|---|---|
| 起動時に「トークンを指定してください」と出る | 環境変数 `BTO_HARDWARE_TOKEN` が設定されていない。手順 2 と同じウィンドウで起動する |
| 起動時に「16 文字以上にしてください」と出る | トークンが短いか、使えない文字が入っている |
| 起動時に「待ち受けられません」と出る | ポートがほかのプログラムに使われている。`--http 8081` などに変え、ngrok のポートも合わせる |
| 403 Forbidden | `--allowed-host` のドメインが ngrok のドメインと違う |
| 401 Unauthorized | `/mcp` に送っているのに、Bearer ヘッダーがないかトークンが違う |
| 404 Not Found | URL のトークンが違うか、パスが `/mcp` でも `/mcp/<トークン>` でもない |
| ngrok の画面に `ERR_NGROK_8012` などが出る | サーバーが起動していないか、ngrok のポートとサーバーのポートが違う |
| ツールの結果が `DEVICE_NOT_FOUND` | その製品の機器がつながっていない。`bto_hardware list` で確かめる |
| ツールの結果が「チャンネル N の操作は許可されていません」 | `--adubru-allow-channels` に含まれていないチャンネルを操作しようとした |
| ツールの結果が「信号ファイルを --signals（MCP では --adir01p-signals）か…」 | 起動時に `--adir01p-signals` を付けていない |
| ツールの結果が `SIGNAL_NOT_FOUND` | その記憶番号が空か、名前が違う。`adir01p_list_signals` で確かめる |
| ツールの結果が「…の送信は許可されていません」 | `--adir01p-allow-signals` に含まれていない信号を送ろうとした |
| 使いたい製品のツールが一覧にない | `--products` でその製品を外している。または `--read-only` で書き込み系のツールを外している |

## Linux / macOS の場合

トークンの作成とサーバーの起動を、次のように読み替えてください。

```sh
export BTO_HARDWARE_TOKEN=$(openssl rand -hex 24)
echo "$BTO_HARDWARE_TOKEN"   # 控えておく
bto_hardware mcp --http 8080 --allowed-host xxxx.ngrok-free.dev \
  --adubru-allow-channels 1,2 \
  --adir01p-signals ~/ir/signals.csv --adir01p-allow-signals 1,2
```

動作の確認は curl で行います。

```sh
B=https://xxxx.ngrok-free.dev
curl -s -o /dev/null -w "%{http_code}\n" -X POST "$B/mcp"    # 401
curl -s -H "Content-Type: application/json" \
  -H "Accept: application/json, text/event-stream" \
  -H "MCP-Protocol-Version: 2025-06-18" \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_devices","arguments":{}}}' \
  "$B/mcp/$BTO_HARDWARE_TOKEN"
```

## 動作を確認した範囲

HTTP のトランスポート（認証、Host の検証、セッションなしの JSON 応答）は、統合前の `bto_adubru` / `bto_adir01p` と同じ実装です。統合前に確かめたことと、統合後に確かめたことは次のとおりです。

- 2026-12-02（統合前の `bto_adubru`）: Windows 11 と ADUBRU5 の実機で、ngrok 3.39 の公開 URL を通して次を確かめた。リクエストは curl から送った
  - 認証
  - 状態の読み取り
  - ON / OFF
  - パルス（`wait: false` を含む）
  - チャンネルの制限
- 統合後の `bto_hardware`: 1 つのトークンで両製品のツールを呼べることを、モックの基板を使った自動テストで確かめた
- 2026-12-17（統合後の `bto_hardware`）: Windows 11 で ADUBRU5 と ADIR01P を同時につなぎ、ローカル（`http://127.0.0.1`、ngrok なし）で次を確かめた。リクエストは curl から送った
  - 1 つのトークンで、`/mcp`（Bearer）からは `list_devices`、`/mcp/<トークン>` からは `adubru_pulse_relay` と `adir01p_send_signal` が実機で動く
  - トークンが違うと、Bearer は 401、URL は 404 になる
  - Windows の curl でコマンドライン引数（`-d`）に日本語を書くと、UTF-8 で送られずにサーバーが拒否する（HTTP 415）。日本語の信号名を送るときは、UTF-8 で保存したファイルを `--data-binary @body.json` で送るか、記憶番号で指定する
- まだ確かめていないこと
  - 統合後の、ngrok の公開 URL を通した確認
  - ChatGPT / Claude の Web 版からの接続
