# Keep It Cold ARM64: ビルド手順の保管と照合

ここで作るのは、対応ソースに添える**ビルド手順とその根拠**です。
コンソールの通知アーカイブとは別です。この手順はネットワークから取得したり、ゲストや保管済みのワークフローを実行したりしません。
このアーカイブの検証だけでは、対応ソースがすべて揃ったこと、再配布の可否、ブラウザーで動いたこと、公開済みであることは確認できません。

## 確認済みの過去のビルド

次に組み立てる候補は、TenkaCloud `2ebc47f73efeb0c64a046bfcd17d2872534838e9` と TenkaCloudSimulator `973896b36a80c047bd3c44669c37824b53f008e0` です。以下は、手順の根拠として保管する以前のビルドの記録で、次の候補の検証には使いません。

- TenkaCloud はコミット `1991c369af9ebc89fb14da8643f819626fd07c50`、ツリー `685990091560177c24411081ac77c3ab62d1ec77`。
- TenkaCloudSimulator #915 はコミット `3db2a08c04175af48f28bb7baeb2adcd7fea255f`、ツリー `36eca85acd6bb6237a8ff640a86ae93ba404b8ef`。
- [Ubuntu 22.04 ARM64 の検証](https://github.com/susumutomita/TenkaCloud/actions/runs/49979936248/job/154058369208)では同一ディスクの 2 ビルド、ブラウザー上の防御手順、同じディスクでの署名付き Debian 入力の計測が通った。ワークフローの原文と、そのログの関係する行を保管する。検証済みのディスクは 112,340,992 B、SHA-256 は `1ad01b3ef9d310ad603b8d8e4165c8a798ab98c43b3c3b21e16ea886fffee16e`。外部入力の計測は 556 点、848,988,160 B、SHA-256 `930217fb9e4902196fe15de765afcc086873b91cbb6281301832b474b1650e69`である。この実行は成果物を保存していない。ログの数値は成果物本体ではない。
- `debian-kit/` は当時の source kit コミット `d8a6094d516d78b81c71dab8ea68ed96f34aef95` の原文である。ゲストのパッケージを 151 件から 186 件に増やす固定ロック、署名検証、実ディスクから通知を取り出す手順、外部入力の正規化と計測を含む。ロックの SHA-256、20 個の原文、保管用マニフェストと独立したシェルの SHA-256 を照合する。
- Unkernel は `8c60aa603a3e57e385b2abc7217702faf9a6cf81`、ツリー `d2a6cd6cd9a6d4f973ed8273f19203e3da8a8439`。外部入力内の元ソース `unkernel-8c60aa6.tar.gz` は 5,211,724 B、SHA-256 `6fdec736fd289f7109cb7d4524703994084873a189afd320bfacd46fad9d76fa`。ビルド手順、46 個の順序付き Linux パッチ、3 個の LLVM パッチ、2 個の EROFS パッチ、原文ライセンスを保持する。Ubuntu 22.04 側で使用した `mktree.py` の GNU 形式から PAX 形式への一箇所の変更も、当時のワークフローと元ファイルに結び付け、別の差分とハッシュを残す。
- [Unkernel 自身のリリース実行](https://github.com/pithings/unkernel/actions/runs/48691580366/job/149668125905)は別である。Clang 22.1.8 のパッケージと LLVM の元コミット `ca7933e47d3a3451d81e72ac174dcb5aa28b59d1`、復元されたツールチェインのキー、カーネルのバナーが報告したパッチ済み LLD の識別子 `7e959b5dadcfdde3162f33655eb8ee05d0817873` を区別する。この実行はリンカーをキャッシュから復元した。当時のキャッシュ内のリンカーバイナリやパッチ適用後の Git ツリーは未取得である。これらを確認したとも、LLVM をゲストに配布するとも扱わない。元の LLVM、LLD、libunwind の原文ライセンスは別に収録する。

## 保管された材料の見方

`historical.lock.json` の相対パスから、原文の取得先、コミットや公開ログの出所、ファイルのバイト数と SHA-256 をたどれます。Git から取得したファイルは Git blob ID も検証します。`qualification/` にある観測用 JSON は原文ログの抜粋と出所の記録であり、署名付きビルド証明やダウンロード済みの成果物ではありません。

対応ソース収集では、同じコミットとツリーを読み取り専用 CI で用意し、Jammy ワークフローのビルド設定と `debian-kit/` の入力固定を使います。
実ディスクから通知とパッケージ表を生成し、Go/Node 等のバージョンとビルドされたバイナリを記録してから、ブラウザーで検証したものと同じディスク・ペイロードで外部ソースを計測します。この資料のワークフローを作業用ブランチにそのまま追加、再実行、配布に使わないでください。検証の履歴と設定を確認するためのものです。

## 一時ディレクトリでの検証

材料を `historical.lock.json` に記載されたパスで用意します。出力先は新しい作業ディレクトリです。既存のアーカイブは上書きしません。

```bash
python3 -I -B scripts/release/stage-arm64-base-recipes.py stage-evidence \
  "$HISTORICAL_MATERIALS" "$SCRATCH"
python3 -I -B scripts/release/stage-arm64-base-recipes.py verify \
  "$SCRATCH/build-recipes-evidence-only.tar.gz" "$EXPECTED_ARCHIVE_SHA256"
```

これは `build-recipes-evidence-only.tar.gz` だけを作ります。`reviewed-build-recipes.tar.gz` への名前変更で代用しないでください。
ソースの原文・パッチ・ライセンスは変更されません。アーカイブ内のモードは通常ファイルの `0644` に揃え、元のモードが必要な Unkernel ファイルはロックに Git でのモードを記録しています。再ビルドは、アーカイブから実行権限を推測せず、元の Git ツリーをチェックアウトして行います。

## 新しい候補の手順アーカイブを作る条件

実際の新しい候補と同じ実行から、次のファイルを取得します。テスト用の入力や過去の未保存の計測値で代用しません。

- `guest/before-dpkg.tsv`、`guest/after-dpkg.tsv`、`guest/dpkg-notice-map.json`、`guest/qa-disk.json`: ネイティブビルドと実ディスクから取り出した原文。ソースとパッケージの対応、通知のハッシュ、2 ビルドのディスクの一致を確認する。
- `runtime/arm64-assets.json`、`proof/runtime-inputs.json`、`proof/source-only-review.json`: スキーマ 2 のペイロード、同じディスク、同じ Go バイナリのコミット、外部入力の計測と通知のハッシュを相互に照合する。
- `proof/same-runtime-qualification.json` と `proof/qualifying-workflow.yml`: 新しい検証実行の出所、成功、ワークフローの Git blob、プロダクトと Simulator のコミット・ツリー、ディスク・ペイロード・ソース計測のハッシュ。前者の `kind` は `same-runtime-defensive-qualification-observation`、`repository` は `susumutomita/TenkaCloud`、`runner` は `ubuntu-22.04-arm`、`conclusion` は `success`。`run` と `job` は数値、`workflowCommit` と `workflowGitBlob` は 40 桁。`target` は独立レビューのうち実際にビルドしたプロダクトと Simulator の 4 項目と同一、`diskSha256` はディスク記録の値、`runtimePayloadManifest` と `sourceMeasurement` はそれぞれ該当原文の `bytes` と `sha256`、`releaseReady` は `false`。
- `proof/product-runtime-graph.json`: 実際にコンパイルしたプロダクトと、梱包ツールを実行する checkout を別々に固定し、下のコマンドで比較した結果である。
- `proof/toolchain-versions.json`: `runner` と `qualification`（`run` と `job`）に加えて、同じ検証で測った `versions`（`go`、`node`、`npm`、`python`、`gpgv`、`zig`、`mkfs.erofs` のバージョン文字列）。

個別の手順入力をレビューした時点で、`format: 2`、`scope: arm64-recipe-inputs-only`、`profile: debian-awscli-2.23.6-1-arm64`、`target`（`productCommit`、`productTree`、`packagerCommit`、`packagerTree`、`simulatorCommit`、`simulatorTree`）、`files`（上の相対パスから `bytes` と `sha256`）を含むレビューを確定し、別経路で得た SHA-256 を渡します。このヘルパーはレビューも承認も生成しません。

プロダクトのコミット・ツリーは実際にビルドして検証した Git ツリーです。梱包元のコミット・ツリーは、梱包ツールを実行する変更のない checkout です。ネイティブバイナリ内の `vcs.revision` と検証実行の `target` は、梱包元ではなく、実際にビルドしたプロダクト（および Simulator）を指します。検証の記録に、新しい梱包元で再ビルドしたと書き足さないでください。

梱包元の checkout に両方の正確な Git オブジェクトを入れてから、次を実行します。このコマンドは読み取り専用で、不足オブジェクトをネットワークから取得しません。

```bash
python3 -I -B scripts/release/stage-arm64-base-recipes.py record-product-graph \
  "$PRODUCT_ORIGIN_COMMIT" "$PRODUCT_ORIGIN_TREE" "$SIMULATOR_COMMIT" "$SIMULATOR_TREE" \
  "$PACKAGER_COMMIT" "$PACKAGER_TREE" > "$ACTUAL_CANDIDATE_MATERIALS/proof/product-runtime-graph.json"
```

2 つのコミットの共通祖先との差分ではなく、各コミットにある演習のソース、Pages の処理、ルート・スタイル・配布時のヘッダーを生成するファイルを直接比較します。さらに、配布する 24 個のプロダクト由来のブラウザーファイルと、3 個のソース形式のペイロードを、元の Git blob のバイト数と SHA-256 に結び付けます。生成された設定、SDK や依存パッケージ、修正した通知などは別途固定し、最終配布環境で検証します。

```bash
python3 -I -B scripts/release/stage-arm64-base-recipes.py stage-reviewed \
  "$SCRATCH/build-recipes-evidence-only.tar.gz" "$EXPECTED_ARCHIVE_SHA256" \
  "$ACTUAL_CANDIDATE_MATERIALS" "$INDEPENDENT_RECIPE_REVIEW" "$EXPECTED_REVIEW_SHA256" "$SCRATCH"
```

手順の照合が通った場合だけ `reviewed-build-recipes.tar.gz` を作ります。その場合も `releaseReady: false` です。
フルの Unicode 13 ソース、最終ツールチェイン・SDK と生成物の対応、残りの対応ソース、配布条件、プレビューと本番の通し確認は別途必要です。
