# ARM64 のコンソール通知を組み立てる

対象は Simulator #915 の Open Sans、Unicode 17.0.0 のグラフェム境界テーブル、CLDR 46 の時刻データ、
Unicode 13.0.0 の空白文字データ、Caridy Patiño の日時パターンです。
JavaScript、CSS、JavaScript の通知、フォントのバイトは変えません。ほかのパッケージやデータは確認済みと扱いません。

## 入力と出力

未修正の Simulator ビルドを用意します。Open Sans のフォントは CSS から取り出し、Cloudscape の Git blob ID と照合します。
Unicode 17.0.0 の入力と原文ライセンス、ロック済みの `@marijn/find-cluster-break@1.0.4` の生成手順を用い、
ネットワーク対応の元スクリプトを実行せず、収録されたテーブルをオフラインで再生成します。

ハッシュを確認した FormatJS 資料から、CLDR 46 の全 274 地域の時刻形式、Unicode 13.0.0 の 3 つの正規表現、
クレジットのある Caridy Patiño の正規表現を、配布する JavaScript と照合します。
4 種類のデータおよび正規表現のライセンスを混同せず、Unicode 13.0.0 は同じ 2020 年のソースツリーにあった原文を使います。
Unicode 13.0.0 の完全な `PropList.txt` と `UnicodeData.txt` は、全体の対応ソース収集で別途取得・照合して配布物に含めます。
この通知処理には完全な 2 ファイルを含めません。
照合に使った元のレビュー 2 件（FormatJS と Caridy の JSON）と、ロック済みパッケージから取り出した生成済みモジュール 4 件は、
通知用アーカイブに検証時と同じバイトで含めます。

```bash
python3 -I -B scripts/release/arm64-console-notices-test.py \
  "$RAW_RUNTIME" "$UNICODE_INPUTS" "$LOCKED_FIND_CLUSTER_BREAK" \
  "$FORMATJS_EVIDENCE" "$CARIDY_EVIDENCE" "$LOCKED_FORMATJS"
python3 -I -B scripts/release/stage-arm64-console-notices.py "$RAW_RUNTIME" \
  --unicode-inputs "$UNICODE_INPUTS" --locked-find-cluster-break "$LOCKED_FIND_CLUSTER_BREAK" \
  --formatjs-evidence "$FORMATJS_EVIDENCE" --caridy-evidence "$CARIDY_EVIDENCE" \
  --locked-formatjs "$LOCKED_FORMATJS" --dry-run
```

通常の外部ソース収集は、元の通知を固定しているため、修正済みではなく `RAW_RUNTIME` で行います。
最終候補への梱包は、同じコマンドで `--dry-run` の代わりに次を指定します。

```bash
--base-recipes "$REVIEWED_BASE_RECIPES" --base-recipes-sha256 "$REVIEWED_BASE_SHA256" \
--output "$RUNNER_TEMP/arm64-console-notices"
```

- `runtime-overlay/` の通知 2 つと、生成された場合は `bundle-digests.json` を、最終候補の `runtime/` に重ねます。元のビルドは上書きしません。バンドルの記録では CSS 通知のハッシュだけを更新します。
- `build-recipes.tar.gz` は、元の通知と 2 段階の中間通知、データ・ライセンス・生成手順を収めた `console-notices/console-notice-sources.tar` と、別途レビューした `reviewed-build-recipes.tar.gz` を順に含みます。配布時の最上位パスは増えません。
- `console-notice-receipt.json` が示すのは、この範囲だけです。配布リクエストや全対応ソースのレビューは生成しません。

別途レビューした手順アーカイブがまだない場合、そのオプションを省略すると通知の根拠だけを組み立てます。
最終候補に必要な `sources/build-recipes.tar.gz` は作りません。

指定された手順アーカイブは、SHA-256 の一致に加え、順序付きの通常ファイルだけを収めた正規化 USTAR として
最後まで走査します。これはコンテナ形式の確認です。必須のビルド手順やすべての対応ソースが揃っているかは、
実際のファイル一覧を固定して別途確認する必要があります。通知の出力やテスト用アーカイブは、配布可否の根拠にしません。

## 保管した入力だけで通知を再生成する

元の調査ディレクトリは不要です。信頼済みの製品チェックアウトから、同じ未修正の Simulator ビルドと通知用アーカイブを指定します。

```bash
python3 -I -B scripts/release/stage-arm64-console-notices.py "$RAW_RUNTIME" \
  --replay "$SCOPED_NOTICE_SOURCES_TAR"
```

アーカイブ内のスクリプトは実行せず、製品側のスクリプトで各入力と収録済みデータを照合します。
通知と証拠アーカイブを再生成し、元の証拠アーカイブとバイト単位で一致したときだけ検証結果を返します。
Unicode 13.0.0 の完全な元データなど、通知の範囲外のソース確認は引き続き別です。
