# Keep It Cold ARM64 の検証済み素材を同じランナーで用意する

この手順は素材を一時ディレクトリに揃えるところまでです。Actions artifact の保管、公開、ARM64 への切り替えは行いません。既存の上級編には触れません。

## 検証済みの実行と、そこから取れないもの

[Jammy ARM64 の検証](https://github.com/susumutomita/TenkaCloud/actions/runs/50007581204/job/154148781593)では同じディスクを 2 回ビルドし、通常の上級編入口から Chrome で最後まで通しました。CLI での読み戻しと再挑戦も確認しました。署名付き外部ソースの計測も同じ実行です。これらは公開版の確認ではありません。

検証レシピは TenkaCloud のコミット 204183bfc212b999d64cbde3c39bfb6de196e69b にある
.github/workflows/verify-cold-jammy-assembly-records.yml です。Git blob は fd8f5142a7c904a7b547b8df3f46387282c947f4 です。このワークフローは履歴として保管し、そのまま起動しません。

現在の Actions artifact は SHA-256 / パッケージ表など 8 ファイルだけの記録です。ランタイム、分割ディスク、848,988,160 B の外部入力アーカイブはアップロードされませんでした。過去の artifact に名前を付け直してもシェルや転送元にはなりません。

## 何を、どこで再現するか

`ubuntu-22.04-arm` の 1 つの検証ジョブに、別々の変更のない checkout を置きます。

| checkout | コミット | ツリーまたは役割 |
| --- | --- | --- |
| product | 1991c369af9ebc89fb14da8643f819626fd07c50 | 685990091560177c24411081ac77c3ab62d1ec77 |
| simulator | 3db2a08c04175af48f28bb7baeb2adcd7fea255f | 36eca85acd6bb6237a8ff640a86ae93ba404b8ef |
| unkernel-pinned | 8c60aa603a3e57e385b2abc7217702faf9a6cf81 | ノーマルの Debian ゲストとビルドレシピ |
| source-kit | d8a6094d516d78b81c71dab8ea68ed96f34aef95 | 署名検証と入力アーカイブ収集 |
| packager | 独立レビューで固定 | 対応ソースと最終構成を組み立てるコード。実際にビルドした product とは区別 |

検証済みワークフローの以下の 4 つの処理を順に使用します。後続にいつも進む条件は付けず、各ステップに失敗したら生データを作りません。

1. Verify the exact trees and build the guest, stock console and Ubuntu-only runner
2. Build the ephemeral Debian CLI image and stage only the alternate runtime
3. Check actual routed Pages responses and play the complete defensive path in sandboxed Chromium
4. Measure signed sources on the same image tested above

checkout の認証情報を保持しません。Node は実測した v24.24.0 に固定し、Go 1.26.12、npm 11.21.3、Python 3.10.12、gpgv 2.2.27、Zig 0.16.0、mkfs.erofs 1.9.4 と、原文の入力ハッシュを確認します。通常の防御ハンズオンをループバックだけで通します。実 AWS、公開 Pages、利用者のブラウザにはアクセスしません。旧ワークフローの末尾の記録用 artifact 作成・アップロードはコピーしません。

署名付きソースの計測は、補正前のコンソールで実行します。計測後に [コンソール通知とビルド手順](./arm64-console-notices.md)に従い補正した通知を別のディレクトリに作ります。最終候補では JS、CSS、その他の実行ファイルを差し替えません。

## 作るフォルダ

| ステージする場所 | 実ファイル |
| --- | --- |
| inputs/runtime/ | 同じランナーの cold-stock/site/keep-it-cold/practice/arm64-e2e-proof/。通知 2 件と、必要なら対応する bundle-digests.json だけを、レビューされた runtime-overlay/ から読む |
| inputs/disk/ | cold-stock/site/keep-it-cold/arm64-disk-manifest.json と同じ場所の arm64-parts/。112,340,992 B の実ディスクをパーツ順に検証 |
| inputs/sources/external-inputs.tar | 同じランナーに 1 つだけ作られる cold-arm64-source-only.*/external-inputs.tar。署名付き 556 件 |
| inputs/sources/guest-dpkg.tsv | 同じランナーの cold-stock/debian-qa/after-1.tsv |
| inputs/sources/build-recipes.tar.gz | 別レシピでレビューした同一候補のビルド手順と通知原文のアーカイブ。証拠用アーカイブのリネームは不可 |
| inputs/sources/remaining-sources.tar.gz と inputs/sources/README.md | [素材の独立レビュー](./arm64-practice-materials.md)に従って完成した追加の対応ソースと再構築手順 |
| review.json、browser-package-lock.json | 同じ候補用の独立レビューと、Playwright 1.62.0、Wrangler 4.173.1 だけをトップレベル依存に置く独立レビュー済み npm lock |

TenkaCloud と TenkaCloudSimulator の主ソースアーカイブは、このフォルダへ入れません。後続の素材ジョブが固定 Git ツリーから作ります。レビューは主ソース 2 点もバイト数・ハッシュで固定します。署名付きソースの計測だけでは再配布を許可しません。

独立レビューで format 1、scope: stage-independently-reviewed-arm64-public-raw、redistribution: independently-reviewed-public-actions-artifacts、packagerCommit、packagerTree、baseRecipeReviewSha256、remainingInventorySha256、closureReviewSha256、toolsLockSha256 と expected.reviewSha256 を固定します。これは最終公開承認とは別です。レビューに添えた同じファイルからその場でハッシュを計算し、独立承認に代用しないでください。承認 JSON が固定するコミットには、その承認 JSON 自体を含めません。

レビュー済みディレクトリには上表の review.json、browser-package-lock.json、runtime-overlay/ と sources/ の 3 ファイルを用意してください。新しい出力先には、空き容量としてレビュー済みファイルの合計と 64 MiB の余裕が必要です。新しい出力先はチェックアウトの外に置きます。Git が無視するディレクトリも例外にしません。
素材の検証には、分割したランタイム 7 点とディスクのハッシュ、外部アーカイブ内の CPython 用ソース 6 点の照合を含みます。
Linux の上書きしないリネームを使い、すべての照合が成功した場合だけ出力を置きます。
同名の出力がある場合や、ファイルシステムがこの操作に対応しない場合は失敗として扱います。以下は素材収集の後、アップロードなしで実行するコマンドです。

~~~bash
set -euo pipefail
shopt -s nullglob
source_measurements=("$RUNNER_TEMP"/cold-arm64-source-only.*)
test "${#source_measurements[@]}" -eq 1
env -i PATH="$PATH" LC_ALL=C TZ=UTC python3 -I -B \
  "$PACKAGER/scripts/release/stage-arm64-qualified-public-raw.py" \
  "$RUNNER_TEMP/cold-stock" "${source_measurements[0]}" "$REVIEWED_INPUTS" \
  "$DETACHED_RAW_STAGING_APPROVAL" "$APPROVAL_SHA256" "$RUNNER_TEMP/keep-it-cold-arm64-raw"
~~~

この出力はローカルの素材フォルダです。既存の materializer に渡すための将来の artifact は、同じリポジトリの保護された main への workflow_dispatch、`ubuntu-22.04-arm`、独立承認を使う専用の Environment、新しい不変のワークフロー・ソースが必要です。専用の公開可能素材だけを、アーティファクト名 keep-it-cold-arm64-qualified-public-raw、成功したステップ名 Retain only approved public raw materials として転送します。この段階も別のレビュー対象です。公開リポジトリの artifact は非公開保管庫ではありません。この文書・スクリプトはそのステップを追加せず、ID・保管 ZIP のハッシュ、後続の sealed 候補・本番承認も生成しません。
