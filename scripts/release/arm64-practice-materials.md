# 64ビット上級編の素材を独立レビュー後に再構成する

この工程は、同じソースと配布ファイルを再構成して、後続のブラウザー検証へ渡します。公開版の作成、ライセンスや対応ソースの承認、本番でのプレイ確認は行いません。

公開リポジトリの Actions artifact は、GitHub にログインしたリポジトリ読者が取得できます。Environment の承認は実行の制限であって、非公開ストレージではありません。外部に渡せる条件を独立して確認したファイルだけを扱います。認証情報、ログ、セッション、社内資料、実利用者の記録、テスト用証明書は置かないでください。[GitHub の artifact ダウンロードの説明](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/download-workflow-artifacts)

## どこから何を持ってくるか

| 素材 | 個別に確かめた出所と状態 |
| --- | --- |
| TenkaCloud の主ソース | [2ebc47f73efeb0c64a046bfcd17d2872534838e9](https://github.com/susumutomita/TenkaCloud/tree/2ebc47f73efeb0c64a046bfcd17d2872534838e9)、ツリー `2d58a0a27dee876a40ca37424bb0094bf8353087`。固定の `git archive` と `gzip -n -6` で 40,869,954 B、SHA-256 `782fc5e3cfba2efc0fea71fe9219cbd9f312a228945da510504adb9b941bd692`。 |
| Simulator の主ソース | [973896b36a80c047bd3c44669c37824b53f008e0](https://github.com/susumutomita/TenkaCloudSimulator/tree/973896b36a80c047bd3c44669c37824b53f008e0)、ツリー `4c5b8ec46574e9ca0ba3a04e5034c84f536d65b6`。同じ方法で 34,854,460 B、SHA-256 `79d5261b2bda57d28b5d3123f6e7280889e5d7262a179348a2cc83c620a73806`。両方の固定値は[主ソースと公開入力のジョブ](https://github.com/susumutomita/TenkaCloud/actions/runs/51738287871/job/159942995086)で確かめました。 |
| 外部入力 556 件 | 同じ[実機の計測](https://github.com/susumutomita/TenkaCloud/actions/runs/51733925079/job/159929069289)で組み立てた `external-inputs.tar`。849,029,120 B、SHA-256 `035bee14a4e327abd40c71009b0e178495184b9955fb6ea10e202239df8bf09f`。手順は[レビュー済みの Debian ソース収集キット](https://github.com/susumutomita/TenkaCloud/tree/d8a6094d516d78b81c71dab8ea68ed96f34aef95/scripts/release/arm64-debian-source-verification)を、[`arm64-practice-qualification/`](./arm64-practice-qualification/README.md) で今の版に合わせたものです。Debian の署名済み一覧と、正確な Unkernel・関連入力を照合します。計測したアーカイブは保管していません。 |
| ランタイムとディスク | 同じ計測で 2 回組み立てて一致した Debian ARM64 ディスクは 112,340,992 B、SHA-256 `1ad01b3ef9d310ad603b8d8e4165c8a798ab98c43b3c3b21e16ea886fffee16e`。7 ファイルのペイロード、SDK、コンソール、通知と、分割したディスクのすべてが必要です。計測が残すのはサイズと SHA-256 だけで、ファイルは保管していません。 |
| ビルド手順とゲストの記録 | [既存の独立レビュー手順](./arm64-base-recipes/README.md)で、正確な候補の記録とともに生成した `build-recipes.tar.gz`、`guest-dpkg.tsv` と `README.md`。コンソールの通知を生成した元データと手順も含みます。過去の証拠をファイル名だけ変更したものは受け付けません。 |
| 残りの対応ソース | [主ソースと公開入力のジョブ](https://github.com/susumutomita/TenkaCloud/actions/runs/51738287871/job/159942995086)で取得し直した公開入力 352 件は、合計 136,039,398 B です。npm 公式レジストリ、Go の公式配布元とモジュールプロキシ、SQLite 公式配布元、Rust の公式配布元と crates.io、Debian の snapshot、Unicode Consortium・WASI・コンソール上流の固定 Git リビジョンを使いました。352 件は下限であり、対応ソースがすべて揃ったという確認ではありません。 |
| 検証用のブラウザーツール | 後続の [ブラウザー検証](./arm64-practice-bridge.md)が要求する、別途レビュー済みの npm lock。ツール名とバージョンだけでは受け付けません。最終 Chromium ツリーの承認と実走も別に行います。 |

352 件の一覧は `arm64-practice-materials-inputs/remaining-public-inputs.lock.json.orig` です。Git の blob は `cb75c29084fcf90da8f53ab020d8cc1e29b741e4`、SHA-256 は `cc62cb132a8e2e2911faa5c80b8f851b468d673a7077e72349c4b093677de7bb` です。拡張子 `.orig` は元のバイトを整形で変更しないためです。

`unkernel/` と `debian/` は、配布するバイナリに静的に組み込まれた Rust のソースです。バイナリだけを見ると気づきにくいため、次の方法で確かめました。

| バイナリ | 含まれるもの | 確かめ方 |
| --- | --- | --- |
| `kwvk-naga.wasm` | Rust 1.100.1 の標準ライブラリ | 固定した Unkernel のソースから組み立て直し、バイト単位で一致 |
| `xwayland-satellite` | Rust 1.99.1 の標準ライブラリと、Fedora のソースパッケージに入っている crate | バイナリに残るソースのパスを、上流の `Cargo.lock` と標準ライブラリの crate に照合 |
| `sqv` | Rust 1.85.0 の標準ライブラリと、Debian の `Built-Using`、`Static-Built-Using` にあるソース | 署名済みの索引の宣言と、バイナリに残るパスを照合 |
| `python3-bcrypt` | Rust 1.85.0 の標準ライブラリと、同じ宣言にあるソース。宣言にない 13 個のソース | 宣言には直接の依存しかないため、`cargo tree` の実行時の依存と、バイナリに残るパスから補った |

Debian の `rustc` の元アーカイブは 83,014,324 B あり、標準ライブラリ以外はバイナリに入らないため加えていません。代わりに、公式の `rust-src` 1.85.0 と、標準ライブラリが使う crate 12 個を加えています。これで足りるかは、`debian-guest` の独立レビューで判断します。
ゲストのパッケージや Unkernel を更新するときは、この表を確かめ直します。

次のパスを変えると、固定した製品コミットと梱包側の内容が一致しなくなり、64 ビット版を組み立てられなくなります。変えたときは、製品コミットを固定し直して計測します。対象は `stage-arm64-base-recipes.py` の `GRAPH_OBJECTS` にあり、`examples/keep-it-cold` と `functions` を含みます。

`remaining-sources.tar.gz` の先頭には `SOURCE-INVENTORY.json`、次に独立レビュー済みの `CLOSURE-REVIEW.json` を置きます。一覧には `format: 1`、`scope: independently-reviewed-public-remaining-sources`、対象の `target`（プロダクトと Simulator のコミット・ツリー）と、相対パスごとの `members`（`bytes` と `sha256`）が必要です。そのあとに、一覧どおりのファイルをソート順の USTAR で収めます。既知の 352 件は同じ名前、同じバイト数、同じ SHA-256 で含めます。以前の証拠用アーカイブは、名前を変えたり、取得し直したりしただけでは使えません。このリポジトリは新しい一覧や承認を自動生成しません。

対応ソースの確認では、今ある 352 件に加え、以下の項目を確認します。

- Unkernel SDK のコンパイラとリンカの出所、配布する WebAssembly のソース。
- コンソールの編集可能な元データ、生成物、派生データの通知。
- 復旧用の Python と WASI が使う libc と生成ヘッダー、ビルド手順と通知。
- Go と SQLite のリンク済み依存関係、実際のネイティブバイナリと WebAssembly の再現手順。
- Debian ゲストに入ったバイナリと署名済みソースの対応、同梱する通知。

`CLOSURE-REVIEW.json` は `format: 1`、`scope: independent-arm64-profile-source-closure`、対象の `profile` と `target`、`baseRecipeReviewSha256`、上記の項目に対応する `slots` を持ちます。各項目には、実際に配布するファイルの `runtimeSubjects`、既存ソースアーカイブの `existingPacks`、追加ソースの `remainingMembers` と、`closure-evidence/` 以下に保管する `evidence` を記録します。出所や配布条件を確認したレビュー担当者が、項目ごとの `findings` に、判断と根拠、確認したソースの参照先を記載します。352 件に追加するファイルは、少なくとも 1 つの項目に紐づけます。コードは独立レビューの固定値、対象ファイルのバイト、ソースの参照、判断の記録を照合します。コード自体が配布条件を判断するわけではありません。

復旧用の Python と、Simulator が使う Go の SQLite は別の入力です。Python は CPython 3.12.16、SQLite 3.54.1、WASI SDK 34.0 を使います。Go 側は `github.com/ncruces/go-sqlite3@v0.30.0`、SQLite 3.51.0、WASI SDK 27.0 を使います。両方が WASI を使っていても、互いの libc や SDK の出所にはできません。

`recovery-wasi` では、`cpythonWasiSources` に Python の `identity` と外部ソースの `externalMembers` を記録します。外部アーカイブの全体ハッシュだけではなく、対象の 6 ファイルを取り出さずに照合します。`native-go-sqlite` では、`ncrucesWasiSources` に Go 側の `identity` と残りのソースの `remainingMembers` を記録します。各判断は、同じ側の具体的な素材を参照します。Python に追加の元データが必要な場合は `wasi/python/` に置き、Go 側の `wasi/source/` を代用しません。

現在、この形式の実際のレビュー記録はありません。過去の記録に新しい名前を付けても代用できません。レビュー対象の資料が揃うまでは、この工程も未実行です。

## 誰が何を承認するか

保護された main で実行した、別途承認済みの ARM64 の素材検証ジョブから、公開可能な生データだけを受け取ります。素材を出すジョブは、同じリポジトリの固定の実行・試行・コミット・ワークフローファイルに結び付きます。GitHub が記録した artifact ID、サイズ、SHA-256 も一致させます。現在取得できる過去の小さな記録を、素材の代わりにはしません。

入力 artifact は `keep-it-cold-arm64-qualified-public-raw`、アップロードのステップ名は `Retain only approved public raw materials` です。ZIP には `review.json`、`browser-package-lock.json`、そして `inputs/` 以下のレビューと一致するファイルだけを置きます。2 つの主ソースは受け取りません。固定の Git ツリーからこのジョブが再構成します。以後、候補の構成を再現するだけで、書き換えはしません。

このジョブ自体はデフォルトでは動きません。メンテナーは Environment `keep-it-cold-arm64-public-materializer` を用意し、保護された main と独立した承認者だけに制限します。自己承認とバイパスは許可しません。Environment の `ARM64_MATERIALS_APPROVAL` と `ARM64_MATERIALS_APPROVAL_SHA256` に承認 JSON と別経路で確定した固定値を登録し、`ARM64_MATERIALS_MAIN_SHA` を承認対象のコミットに設定してから手動実行します。この変更は設定も実行も行いません。

承認 JSON に必要な項目は以下のとおりです。

- `format: 1`、`scope: assemble-reviewed-arm64-public-materials`、`redistribution: independently-reviewed-public-actions-artifacts`。
- `packagerCommit`、`packagerTree`、`baseRecipeReviewSha256`、`remainingInventorySha256`、`closureReviewSha256`、`toolsLockSha256`。
- `expected` は候補の `bytes`、`sha256`、`manifestSha256`、`reviewSha256`。
- `transport` は `runId`、`runAttempt`、`jobId`、`jobName`、`artifactId`、`workflowPath`、`workflowGitBlob`、`headSha`、保管された ZIP の `bytes` と `sha256`。取得先を URL で差し替えることはできません。

独立レビューの承認値は、それ自身が固定するコミットに含めません。候補は Ubuntu 24.04 の通常の候補作成と同じ道具で二重検証します。ソースのツリー、配布物、マニフェストのハッシュが違えば、承認済みとして保管しません。唯一の出力 artifact は `keep-it-cold-arm64-sealed-materials` で、中身は `keep-it-cold-arm64.tar.gz`、`review.json`、`browser-package-lock.json` の 3 ファイルです。候補は、その後の Jammy 上の実際のブラウザー検証で、圧縮し直さずそのまま使います。

## 現在、実行できない理由

正確な Jammy ランタイムとディスク、対応ソース一式、クリーンな梱包元に紐づくビルド手順の、同一候補の全ファイルが未保管です。352 件だけでは、Unkernel の変更済みリンカの材料や、WASI とコンソールの生成物に対応するソース、各素材の再配布条件も確定しません。review、完全な追加ソースの一覧、ブラウザーのツール lock、公開可能な生データの artifact がそろう前に、このジョブは動かせません。

## 任意のローカル確認

契約テストと、取得用ロックの下記の確認では、外部から素材を取得しません。

```bash
python3 -I -B scripts/release/arm64-practice-materials-test.py
python3 -I -B scripts/release/arm64-practice-materials-inputs/acquire-materials.py --check-lock
```

必要な素材が揃った場合は、以下のコマンドでローカルに再構成します。

```bash
python3 -I -B scripts/release/arm64-practice-materials.py offline \
  "$REVIEWED_RAW_DIRECTORY" "$PINNED_SIMULATOR_CHECKOUT" "$FRESH_OUTPUT" \
  "$DETACHED_APPROVAL" "$APPROVAL_SHA256"
```

このコマンドは GitHub の token を受け取りません。素材と出力先を同じファイルシステム上の別ディレクトリに置きます。不足している入力は補わず、失敗として扱います。新しい候補の最初の組み立ては、既存の [候補作成](./arm64-practice-candidate.md) を使い、その実物を独立してレビューしてください。このコマンドはその承認済みの候補を再現するためのものです。
