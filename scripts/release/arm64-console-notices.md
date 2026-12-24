# ARM64 のコンソール通知を組み立てる

対象は、固定した Simulator（`973896b3`）のコンソールに入る Open Sans、Unicode 17.0.0 のグラフェム境界テーブル、CLDR 46 の時刻データ、
Unicode 13.0.0 の空白文字データ、Caridy Patiño の日時パターンです。
JavaScript、CSS、JavaScript の通知、フォントのバイトは変えません。ほかのパッケージやデータは確認済みと扱いません。

## 入力と出力

未修正の Simulator ビルドを用意します。Open Sans のフォントは CSS から取り出し、Cloudscape の Git blob ID と照合します。
Unicode 17.0.0 の入力と原文ライセンス、ロック済みの `@marijn/find-cluster-break@1.0.4` の生成手順を用い、
ネットワーク対応の元スクリプトを実行せず、収録されたテーブルをオフラインで再生成します。

CLDR 46 の全 274 地域の時刻形式、Unicode 13.0.0 の 3 つの正規表現、クレジットのある Caridy Patiño の正規表現は、
それぞれの公式の元データから計算し直して、配布する JavaScript と照合します。人が作ったレビュー記録は入力にしません。
4 種類のデータおよび正規表現のライセンスを混同せず、Unicode 13.0.0 は同じ 2020 年のソースツリーにあった原文を使います。

入力は次の 5 つのディレクトリに分けて置きます。バイト数と SHA-256 は、照合するスクリプトに固定してあります。

| ディレクトリ | 置くファイル | 取得元 |
| --- | --- | --- |
| `UNICODE_INPUTS` | `GraphemeBreakProperty-17.0.0.txt`、`UNICODE-LICENSE-V3.txt` | `unicode-org/unicodetools` の `dab2709cbea876ec702b6cb150921e8e611e4891` |
| `LOCKED_FIND_CLUSTER_BREAK` | npm の `@marijn/find-cluster-break@1.0.4` を展開したもの | npm registry |
| `FORMATJS_EVIDENCE` | `cldr-46/timeData.json`、`cldr-46/LICENSE` | `unicode-org/cldr-json` の `46.0.0`、`cldr-json/cldr-core/` |
| `FORMATJS_EVIDENCE` | `unicode-13.0.0/PropList.txt`、`unicode-13.0.0/UnicodeData.txt`、`UNICODE-13-ORIGINAL-2020-LICENSE.evidence.txt` | `unicode-org/unicodetools` の `845c658ed9b9acb64177a6f5ccab273f84d82457` |
| `CARIDY_EVIDENCE` | `index.js`、`LICENSE` | `caridy/intl-datetimeformat-pattern` の `079a7bcb88a3f3cc253fc1f024b3420fd9e0dd92` |
| `LOCKED_FORMATJS` | `icu-messageformat-parser/lib/`、`icu-skeleton-parser/lib/` | npm の `@formatjs/icu-messageformat-parser@2.11.4` と `@formatjs/icu-skeleton-parser@1.8.16` |

Unicode 13.0.0 の完全な `PropList.txt` と `UnicodeData.txt`、ロック済みパッケージから取り出した生成済みモジュール 4 件は、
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

- `runtime-overlay/` の通知 2 つと、生成された場合は `bundle-digests.json` を最終候補の `runtime/` に重ねる。元のビルドは上書きしない。バンドルの記録では CSS 通知のハッシュだけを更新する。
- `build-recipes.tar.gz` は、元の通知と 2 段階の中間通知、データ・ライセンス・生成手順を収めた `console-notices/console-notice-sources.tar` と、別途レビューした `reviewed-build-recipes.tar.gz` を順に含む。配布時の最上位パスは増えない。
- `console-notice-receipt.json` はコンソール通知の記録である。配布リクエストや対応ソース全体のレビューは生成しない。

別途レビューした手順アーカイブがまだない場合、そのオプションを省略すると通知の根拠だけを組み立てます。
最終候補に必要な `sources/build-recipes.tar.gz` は作りません。

指定された手順アーカイブは、SHA-256 の一致に加え、順序付きの通常ファイルだけを収めた正規化 USTAR として
最後まで走査します。これはコンテナ形式の確認です。必須のビルド手順やすべての対応ソースが揃っているかは、
実際のファイル一覧を固定して別途確認します。通知の出力やテスト用アーカイブは、配布可否の根拠にしません。

## 保管した入力だけで通知を再生成する

元の調査ディレクトリは不要です。信頼済みの製品チェックアウトから、同じ未修正の Simulator ビルドと通知用アーカイブを指定します。

```bash
python3 -I -B scripts/release/stage-arm64-console-notices.py "$RAW_RUNTIME" \
  --replay "$SCOPED_NOTICE_SOURCES_TAR"
```

アーカイブ内のスクリプトは実行せず、製品側のスクリプトで各入力と収録済みデータを照合します。
通知と証拠アーカイブを再生成し、元の証拠アーカイブとバイト単位で一致したときだけ検証結果を返します。
通知の範囲外のソース確認は引き続き別です。
