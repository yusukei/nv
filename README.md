# nv

Node・npm を uv のように扱う `nv` と、Cloudflare Workers の環境を docker compose のように扱う `wrangler-compose`。2 つのコマンドを、1 つのリポジトリで別々に作る。

| コマンド | 受け持つもの | 持たないもの | 要求仕様 |
|---|---|---|---|
| `nv` | Node・npm を uv のように扱う(Node の版の固定と取得、`sync`・`run`・`x`、スキル、`self update`) | Cloudflare に触れること・Wrangler を動かすこと | [docs/nv](docs/nv/requirements/index.html) |
| `wrangler-compose` | 手元で開発した Workers のサービス群を docker compose のように動かし、リモートへ展開する(`--env <環境名> up / build / down [--purge] / ps / logs / backup / restore`)。その環境を使うアプリの Codemagic に、ビルドに要る値も入れる | Node・npm の取得と版のこと | [docs/wrangler-compose](docs/wrangler-compose/requirements/index.html) |

## 2 つの境目

- wrangler-compose は、nv があれば Wrangler を `nv run wrangler …` で動かし(Node の版はプロジェクトの `.node-version` が決める)、無ければ手元の `node`・`npm` で動かす。どちらでも Wrangler の版はプロジェクトの `package-lock.json` が決め、依存はロックファイルのとおりに道具がそろえる
- nv は Wrangler を使わないプロジェクトでも単独で使える。wrangler-compose も nv 無しで使える
- 2 つは同じ版で同じ Release に載る。更新(`self update`)とエージェント用のスキル(`install skill`)はどちらからでも打て、同じフォルダにあるもう一方も同じ版にする
- wrangler-compose が nv に頼る動き(`nv run`・`nv --version`)は nv の要求仕様の REQ-013 に書き、`crates/nv/tests/wrangler-compose-contract.sh` で確かめる

## 導入

Release から OS に合う `nv` と `wrangler-compose` を取り、同じフォルダ(下の例では `~/.local/bin`)に置く。インストーラも PATH の書き換えも要らない(PATH に入れるかは自分で決める)。wrangler-compose を使わないなら `nv` だけでよい。wrangler-compose だけを使うこともでき(下の例の `for b in nv wrangler-compose` を `for b in wrangler-compose` にする)、そのときは手元の Node(`node`・`npm`)を使う。

macOS はブラウザで取ると隔離の印が付いて止められるので、どの OS もコマンドで取る。

### macOS(Apple Silicon)

```bash
R=https://github.com/yusukei/nv/releases/latest/download; mkdir -p ~/.local/bin && for b in nv wrangler-compose; do curl -fL -o ~/.local/bin/$b "$R/$b-aarch64-apple-darwin" && chmod +x ~/.local/bin/$b; done
```

### macOS(Intel)

```bash
R=https://github.com/yusukei/nv/releases/latest/download; mkdir -p ~/.local/bin && for b in nv wrangler-compose; do curl -fL -o ~/.local/bin/$b "$R/$b-x86_64-apple-darwin" && chmod +x ~/.local/bin/$b; done
```

### Linux(x64)

```bash
R=https://github.com/yusukei/nv/releases/latest/download; mkdir -p ~/.local/bin && for b in nv wrangler-compose; do curl -fL -o ~/.local/bin/$b "$R/$b-x86_64-unknown-linux-musl" && chmod +x ~/.local/bin/$b; done
```

### Windows(x64、PowerShell)

```powershell
$R = "https://github.com/yusukei/nv/releases/latest/download"; $D = "$HOME\.local\bin"; New-Item -ItemType Directory -Force $D | Out-Null; foreach ($b in "nv", "wrangler-compose") { Invoke-WebRequest -OutFile "$D\$b.exe" "$R/$b-x86_64-pc-windows-msvc.exe" }
```

### 入ったかを確かめる

```bash
~/.local/bin/nv --version
```

Windows は `& "$HOME\.local\bin\nv.exe" --version`。以後の更新は `nv self update` か `wrangler-compose self update`(同じフォルダのもう一方も同じ版になる)。

## nv の使い方

```bash
nv node list --remote       # 入れられる Node の版(系列ごとの最新・LTS の名前)
echo 24.11.1 > .node-version
nv add semver               # 依存を足す(package-lock.json が無ければ作る)
nv add --dev typescript     # 開発用の依存
nv remove semver            # 依存を外す
nv sync                     # package-lock.json のとおりに入れる
nv run npm run build        # 揃えた Node・npm で動かす
nv run wrangler deploy      # プロジェクトの依存の道具
nv x cowsay@1.6.0 hello     # プロジェクトに入れずに 1 回動かす
nv install skill            # Claude Code と Codex にスキルを入れる
```

nv のものはすべて `~/.nv` の下に置く(Node・npm のキャッシュ・`nv x` の道具は `~/.nv/cache`)。

## wrangler-compose の使い方

nv と同じフォルダか PATH に nv があれば nv で、無ければ PATH の `node`・`npm` で動かす(上の「導入」)。Wrangler はプロジェクトの依存に入れておく(`nv run npm install --save-dev wrangler@<版>`、nv が無ければ `npm install --save-dev wrangler@<版>`。4.149.0 以上)。エージェントのスキルは `wrangler-compose install skill` でも入る。

プロジェクトの一番上に `wrangler-compose.yaml` を 1 つ置き(展開用のフォルダに分けるなら、そこに置いて `context: ../app` のように Wrangler の入った `package.json` のフォルダを書く)、docker compose と同じ形でサービス(`type: worker / d1 / r2 / kv / queue / codemagic`)を並べる。環境ごとの違いは `${変数}` だけで書き、値は環境変数か `.env.<環境名>`(git に入れない)から入る。R2 のバケットの S3 互換の接続先は、道具が `${WC_R2_<サービス>_S3}` として手元・リモートそれぞれの値を入れる(Worker の `environment` で使う)。手元の S3 互換の API の鍵は、プロジェクトごとの乱数で道具が作り(`.wrangler/compose/local/s3-keys.json`)、Worker の `secrets` に `${WC_R2_<サービス>_S3_KEY}`・`${WC_R2_<サービス>_S3_SECRET}` で渡す(リモートは `${R2_KEY:-${WC_R2_<サービス>_S3_KEY}}` のように自分の鍵を `.env.<環境>` に書く)。例は [tests/fixture](crates/wrangler-compose/tests/fixture/wrangler-compose.yaml)。Worker の静的なファイルは `assets: ./site` とフォルダを書くか、配り方も決めるなら `assets: { directory: ./site, not_found_handling: single-page-application, run_worker_first: ["/api/*"], binding: ASSETS }` のように Wrangler の `assets` と同じ名前で書く(SPA のクライアント側の道に `index.html` が返る。例は [tests/fixture-assets](crates/wrangler-compose/tests/fixture-assets/wrangler-compose.yaml))。

```bash
wrangler-compose --env local up           # 手元で全サービスを起動(ソースを直すと組み直す。Ctrl-C で止める)
wrangler-compose --env local ps           # 動いているか・URL・未適用の D1 移行
wrangler-compose --env local logs -f api  # サービス名つきのログ
wrangler-compose --env local backup       # D1・R2・KV を backups/local/<日時>/ へ
wrangler-compose --env local restore --drop backups/local/<日時>
wrangler-compose --env local down         # 止める(データは残る)
wrangler-compose --env local down --purge # データも消す
wrangler-compose --env local --dry-run up # 何も変えずに、何をするかを示す(どの操作にも付く)
```

`--env local` 以外の名前(`staging`・`pr-123` など)はリモートの環境で、Cloudflare に `<プロジェクト>--<環境>--<名前>`(名前は `name:`、無ければサービスの名前)で建てる。名前がその環境のもの(`<プロジェクト>--<環境>--` で始まる)だけを作り・使い・消す。要るのは一度の `nv run wrangler login` と、`.env.<環境名>` の `CLOUDFLARE_ACCOUNT_ID=<アカウントの ID>`(必須。意図しないアカウントへ出さない・消さないため。環境変数の値が違えば止まる)。

```bash
wrangler-compose --env staging --dry-run up   # 何を作り・上げるかを示す
wrangler-compose --env staging up             # 資源を作り、移行を当て、Worker を上げる(初めての環境は打ち直しで確かめる)
wrangler-compose --env staging ps
wrangler-compose --env staging logs api
wrangler-compose --env staging down
```

リモートのシークレットは、無いときだけ入れる。`.env.<環境名>` で値を変えたときは `up --update-secret` で入れ直す(値を読み返せないため)。

`type: codemagic` のサービスを書くと、リモートの `up` が、その環境の Codemagic のアプリを登録し(ID は `.env.<環境名>` の `CODEMAGIC_APP_ID` に書き足す)、`groups` に書いた値を変数グループに入れる。書いていないグループ・変数は消し、`down` では変数グループを消す(アプリと ID は残す)。`down --purge` ではアプリも消し、`CODEMAGIC_APP_ID` の行も消す。登録するリポジトリは、compose ファイルのあるフォルダの git の設定の origin(`remote.origin.url`)の URL。GitHub のリポジトリは GitHub の API で読み、Codemagic の画面の「GitHub から足す」と同じ形で登録する(非公開のリポジトリは `GITHUB_TOKEN`(環境変数か `.env.<環境名>`)か git の資格で読む。SSH 鍵は使わない)。Codemagic は 1 つのリポジトリに 1 つしかアプリを持たないので、既にあれば登録せずに止まり、その ID を示す(使うなら `CODEMAGIC_APP_ID` に書く)。要るのは Codemagic と GitHub をつなぐこと(Codemagic の GitHub App がリポジトリに届いていないと、`up` は登録したアプリを消して止まる)と、`CODEMAGIC_API_TOKEN`(環境変数か `.env.<環境名>`)を 1 度だけ。書き方は[要求仕様の REQ-021](docs/wrangler-compose/requirements/write.html#req-021)。手元(`--env local`)では Codemagic に触れず、Codemagic のサービスに書いた変数は `.env.local` に無くてもよい。Worker の無いアプリなら、compose ファイルに `type: codemagic` のサービスだけを書けばよい。そのときは Node・Wrangler・`package.json`・Cloudflare のログインは要らない(`up`・`down`・`ps` が Codemagic だけを扱う)。偽の API での試験だけで、本物の Codemagic ではまだ確かめていない。

リモートの `backup`・`restore` と、R2 のバケットがある `down --purge` は、いまは使えない(作り直すまで止めている)。0.1.10 までの版は本物の Cloudflare(無料プラン)で `up`・`ps`・`logs`・`backup`・`down --purge` を確かめた(0.1.11 からは本物では確かめていない)。ただし新しく足した cron が Cloudflare 側で発火しないことがあり(素の `wrangler deploy` でも同じ)、cron は無料プランでアカウントに 5 つまで。手元で動かないものは [docs/wrangler-compose/detail/local-support.html](docs/wrangler-compose/detail/local-support.html) にある。

## 進め方

仕様書は HTML で、ブラウザで [docs/index.html](docs/index.html) を開いて読む。要求仕様と受け入れ条件(`docs/<コマンド>/requirements/`)を決めてから、設計とコードに入る。wrangler-compose が nv に頼るのは、nv の REQ-013 の動きだけ。
