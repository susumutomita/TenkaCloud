# 上級編の ARM64 配布候補を組み立てる

この処理は配布候補を作るだけです。公開、Pages の切り替え、ブラウザーでの動作確認は含みません。
[main CI の候補作成ジョブ](./arm64-practice-producer.md)は、別経路で承認した素材と、同じアーカイブでの検証結果が揃った場合だけ使います。
外部入力の収集だけでは必要なソースはそろいません。依存ライブラリの出所や配布条件が不明な間は、レビューを完了扱いにしないでください。

## 入力

ビルドと対応ソースの確認が終わった候補を読み取り専用で用意します。

- `runtime/` と `disk/` は `stage-arm64-pages-release.mjs` の配布形式に合わせる。実際に検証したペイロードとディスクを分割した状態である。Debian CLI 用のスキーマ 2 の 7 ファイルと対応する通知が必要である。スキーマ 1 または旧インストーラー付きの候補は拒否する。
- `sources/external-inputs.tar` は外部入力の収集処理で検証した USTAR アーカイブである。先頭に `pins/profile.json`、次に固定済みの Debian CLI パッケージ一覧を置く。Simulator のコミットとツリーはレビューの記録と一致させる。AWS 配布のインストーラーを対象にした旧アーカイブは使用しない。
- `sources/TenkaCloud.tar.gz` と `sources/TenkaCloudSimulator.tar.gz` には、実際にビルドした各リビジョンのソースを入れる。
- `sources/guest-dpkg.tsv` には最終ゲストのインストール済みパッケージを記録する。
- `sources/build-recipes.tar.gz` にはビルド時の変更、ツールチェイン、設定、再現用スクリプト、ライセンスの記録を含める。`sources/README.md` には再構築手順を記載する。
- コンソールの通知の組み立ては[別の手順](./arm64-console-notices.md)に従う。外部ソースの収集には未修正の通知を使い、配布候補にだけ修正版を反映する。原文と生成手順は既存の `build-recipes.tar.gz` に含める。アーカイブの形式を機械的に検査するが、必要なファイルがすべて揃っているかは別途レビューする。
- 残りの対応ソースがある場合は、`sources/remaining-sources.tar.gz` に格納する。不明な依存先や欠落しているソースの代わりにはできない。

別途レビューした `review.json` は配布物にも含まれるため、公開できる情報だけを記載します。

- `format`: 数値の `3`
- `scope`: `complete-arm64-corresponding-sources`
- `profile`: `debian-awscli-2.23.6-1-arm64`
- `baseRecipeReviewSha256`: [ビルド手順の独立レビュー](./arm64-base-recipes/README.md)の SHA-256。過去の証拠だけを保管したアーカイブは、名前を変えても受け付けません。
- `productCommit`、`productTree`、`simulatorCommit`、`simulatorTree`: 実際にビルドして検証したプロダクトと Simulator のコミット・ツリーの 40 桁の SHA。
- `packagerCommit`、`packagerTree`: このアーカイブを組み立てるための、変更のない checkout のコミット・ツリー。GitHub Actions の候補 artifact はこの梱包元のコミットに対応する。ネイティブバイナリのコミットを梱包元で上書きしない。
- `files`: 上記ディレクトリを含む相対パスから、バイト数 `bytes` と小文字の `sha256` へのマップ。各 `runtime/` と `disk/` の行には、対応するソースのアーカイブ名を `sources` 配列に記載する。名前は `sources/` を除いたファイル名で、ビルド手順は全体に適用する。

一覧にない入力は取り込みません。ハッシュで独立レビュー済みの入力との一致を確かめます。
検証では、手順アーカイブにある外部入力、最終 DPKG 表、Debian の通知、ペイロードを配布候補と照合します。再展開後はディスクをパーツ順に読み、検証実行のディスクと同じ SHA-256 か確認します。
再現性、対応ソースの充足性、再配布の可否は組み立てだけでは判定できません。

## Linux の読み取り専用 CI で実行

Python 3.12、zlib、Node.js 24 の同一バージョンを固定し、製品の検証済みコミットとツリーをチェックアウトします。
`REVIEW_SHA256` は入力を取得する前に別途確定したレビューの値です。取得直後のファイルから計算して渡さないでください。

```bash
set -eu
python3 -I -B scripts/release/arm64-practice-candidate-test.py
python3 -I -B scripts/release/arm64-practice-candidate.py build \
  "$INPUTS" "$REVIEW" "$REVIEW_SHA256" "$RUNNER_TEMP/candidate" \
  > "$RUNNER_TEMP/candidate-receipt.json"
```

読み取り専用 CI には、出力ディレクトリとは別の変更のない梱包元 checkout と、ビルド元の正確な Git オブジェクトが必要です。
配布アーカイブを作成後、一時作業ツリーを破棄し、実際の Pages 用の展開処理とファイル検査を再実行します。
再展開した対応ソースのレビューも検査します。検査に成功した場合だけ、出力先に `keep-it-cold-arm64.tar.gz` を作ります。
対応ソースは 20 MiB ごとに直接分割します。入力とは別に、作業ツリーと配布アーカイブを同時に置ける空き容量が必要です。

最終候補のブラウザー検証にも成功したら、同じリポジトリの `main` への push で動く `ci.yml` から、
このファイルだけを `keep-it-cold-arm64-candidate` という名前の Actions artifact に含めます。
標準出力の `expected` が公開リクエストの検証値です。Actions が発行する ZIP のサイズ、ダイジェスト、ID は別に確認します。
候補の取得とアップロードを行うジョブは、この組み立て処理には含まれていません。
