# Keep It Cold ARM64 の検証済み素材を同じランナーで用意する

この手順は素材を一時ディレクトリに揃えるところまでです。Actions artifact の保管、公開、ARM64 への切り替えは行いません。既存の上級編には触れません。

## 検証済みの実行と、そこから取れないもの

[ARM64 実機の計測](https://github.com/susumutomita/TenkaCloud/actions/runs/51733925079/job/159929069289)では同じディスクを 2 回ビルドし、通常の上級編入口から Chromium で最後まで通しました。CLI での読み戻しと再挑戦も確認しました。署名付き外部ソースの計測も同じ実行です。これらは公開版の確認ではありません。

手順は、固定した product 自身の [`arm64-practice-qualification/`](./arm64-practice-qualification/README.md) にあるスクリプトです。以前の検証で使ったワークフローは、履歴としてだけ残します。

計測が残すのは、ログに出したサイズと SHA-256 だけです。ランタイム、分割ディスク、849,029,120 B の外部入力アーカイブはアップロードしていません。過去の artifact に名前を付け直しても、転送元にはなりません。

## 何を、どこで再現するか

`ubuntu-22.04-arm` の 1 つの検証ジョブに、別々の変更のない checkout を置きます。

| checkout | コミット | ツリーまたは役割 |
| --- | --- | --- |
| product | 2ebc47f73efeb0c64a046bfcd17d2872534838e9 | 2d58a0a27dee876a40ca37424bb0094bf8353087 |
| simulator | 973896b36a80c047bd3c44669c37824b53f008e0 | 4c5b8ec46574e9ca0ba3a04e5034c84f536d65b6 |
| unkernel-pinned | 8c60aa603a3e57e385b2abc7217702faf9a6cf81 | ノーマルの Debian ゲストとビルドレシピ |
| source-kit | d8a6094d516d78b81c71dab8ea68ed96f34aef95 | 署名検証と入力アーカイブ収集 |
| packager | 独立レビューで固定 | 対応ソースと最終構成を組み立てるコード。実際にビルドした product とは区別 |

product の以下の 4 つのスクリプトを順に使用します。後続にいつも進む条件は付けず、各ステップに失敗したら生データを作りません。

1. `build-inputs.sh`: Simulator、ゲスト用プログラム、コンソールの組み立てと、固定した外部ファイルの取得
2. `stage.sh`: Debian CLI 入りディスクの 2 回の組み立てと、本番と同じ配置
3. `play.sh`: 実際の Pages の応答の確認と、サンドボックス付き Chromium での通しプレイ
4. `measure-sources.sh`: 上で遊んだものと同じビルドに対応する、署名付きソースの計測

checkout の認証情報を保持しません。Node は実測した v24.24.0 に固定し、Go 1.26.12、npm 11.21.3、Python 3.10.12、gpgv 2.2.27、Zig 0.16.0、mkfs.erofs 1.9.4 と、原文の入力ハッシュを確認します。通常の防御ハンズオンをループバックだけで通します。実 AWS、公開 Pages、利用者のブラウザにはアクセスしません。

署名付きソースの計測は、補正前のコンソールで実行します。計測後に [コンソール通知とビルド手順](./arm64-console-notices.md)に従い補正した通知を別のディレクトリに作ります。最終候補では JS、CSS、その他の実行ファイルを差し替えません。

`THIRD-PARTY-NOTICES.txt` は、Unkernel の通知をそのまま残し、[書かれていない部品の表示](./arm64-third-party-additions.md)を後ろに足します。ステージングは、この 2 つをつないだ内容と 1 バイトでも違えば止まります。

~~~bash
cat "$RAW_RUNTIME/THIRD-PARTY-NOTICES.txt" scripts/release/arm64-third-party-additions.md \
  > "$REVIEWED_INPUTS/runtime-overlay/THIRD-PARTY-NOTICES.txt"
~~~

## 作るフォルダ

| ステージする場所 | 実ファイル |
| --- | --- |
| inputs/runtime/ | 同じランナーの cold-stock/site/keep-it-cold/practice/arm64-e2e-proof/。通知 3 件と、必要なら対応する bundle-digests.json だけを、レビューされた runtime-overlay/ から読む |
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

## 保護された main の検証ワークフロー

arm64-practice-qualified-inputs.yml は手動実行専用です。通常の PR や push はネイティブビルドを起動しません。通常の CI が実行するのは、取得なしの契約テストだけです。

メンテナーは保護された main と独立した承認者に制限した Environment **keep-it-cold-arm64-raw-qualification** を先に用意します。自己承認とバイパスは許可しません。リポジトリ変数 ARM64_RAW_QUALIFICATION_MAIN_SHA に、構成をレビューした main の SHA を登録した場合だけジョブが対象になります。この変更は Environment や変数を設定しません。

デフォルトの stage_reviewed=false では、同じ Jammy ARM64 イメージ、通常の上級編、CLI の読み戻しと再挑戦、署名付きソースの計測を順に実行します。実行するのは、固定したコミットの product にある 4 つのスクリプトだけです。いずれかが失敗した場合、後続のステージングには進みません。この検証が証明するのは ARM64 ホスト上で動く ARM64 ゲストです。同じ候補を x86_64 ホストで確認する試験は、候補を封印した後に別途必要です。

結果の要約にはファイル名・サイズ・SHA-256 だけを記録します。実行ログには検証段階、クリアタイム、失敗時の診断が残ります。ソースもログもアーティファクトには含めません。元の npm install は、実行時に間接依存のバージョンを解決します。この手順ではブラウザーツールの全依存を固定していません。ディスクとランタイムは実物のハッシュを照合します。通知を補正する前のランタイムを計測するので、最終レビューでは補正した通知の固定値を使います。配布用のソースや承認用資料は自動生成しません。

### レビュー済み素材を一時保存する場合のみ

stage_reviewed=true には、下記のレビュー済み補助 ZIP が必要です。生の ARM64 候補も、封印済みの候補も入力しません。先にデフォルトの検証で素材のハッシュを取り、対応ソースの充足性と公に渡せる条件を担当者が判断します。この順序なら、候補の ZIP がまだ存在しなくてもレビューを始められます。

補助 ZIP のメンバーは、上表の review.json、browser-package-lock.json、補正した通知 3 件、その通知を使うビルド手順、追加の対応ソース、再構築手順だけです。レビューに含めた場合は、補正後の bundle-digests.json も入れます。パスは runtime-overlay/ と sources/ 以下の表記に従い、ディレクトリエントリやログ、秘密、ランタイムの実体、ディスクを含めません。

実際に再配布できる補助 ZIP が完成した場合だけ、独立した承認者が以下を固定します。

- 補助 ZIP を現在と同じ TenkaCloud リポジトリの公開可能な入力として保管する。タグは keep-it-cold-review-supplement- に ZIP の SHA-256 を続け、アセット名には同じ文字列と .zip を使う。ワークフローはこの固定名から読み取るだけで、アセットやタグを作成しない。
- ARM64_RAW_SUPPLEMENT_APPROVAL に format: 1、scope: reviewed-arm64-qualification-supplement-only、前節の承認を入れた rawApproval、ZIP の bytes と sha256 を入れた supplement を設定する。
- ARM64_RAW_SUPPLEMENT_APPROVAL_SHA256 には、外部から確定した承認 JSON の SHA-256 を設定する。承認も ZIP の固定値もない場合、ネイティブビルドを始める前に止まる。

補助 ZIP の実物は未確認です。これまでの計測の記録、352 件の暫定ソース一覧、既存のフォールバック用アセットでは代用できません。再ビルド前には、承認された ZIP の公開メタデータだけを確認します。ブラウザー検証に承認、トークン、補助 ZIP は渡しません。
ブラウザー検証後に Environment から元の承認と SHA-256 を再度受け取り、その承認に一致する ZIP を取得します。
作業ディレクトリのファイルを承認の代わりには使いません。最後に分割ディスクを順番どおりに読み、Debian CLI の通知も含めて検証済みハッシュと照合します。
このワークフローには素材を保管するステップがないため、出力は実行後に消えます。後続の素材ジョブが認める GitHub Actions の転送を使うには、独立した再配布承認のあとに、その固定ステップを別途レビューします。これを本番への切り替えや公開成功として扱いません。
