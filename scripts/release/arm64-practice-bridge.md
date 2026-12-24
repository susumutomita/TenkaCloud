# 64 ビット上級編の配布ファイルを GitHub Actions 上で通しプレイする

このワークフローは、公開前の候補と同じアーカイブを検査し、ローカルの Pages と Chromium で最後まで操作します。本番の Pages、GitHub Release、AWS には接続しません。成功しても、本番を切り替えたことにはなりません。

## 公開できる素材だけを使う

TenkaCloud は公開リポジトリです。ログインしたリポジトリ読者は [Actions の artifact をダウンロードできます](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/download-workflow-artifacts)。Environment の承認は実行の制限で、非公開ストレージの代わりではありません。この手順で外に出せるのは、**出所と再配布の可否を独立して確認した、誰に見られてもよいファイル**だけです。認証情報、セッション、実データ、社内の素材、ブラウザーの記録、テスト用証明書は含めません。非公開の入力が必要になったときはこの手順を使わず、別の保護される保管先と受け渡しを設計します。

現在の作業には、Jammy で一致したランタイムとディスクの記録、検証済みの外部入力、取得を確認した残りのソースの一部があります。これらの記録だけでは、対応ソース一式の再配布を承認したことにはなりません。残りのソース、関連する通知や再現手順、正確なツールチェインの記録をそろえ、独立レビューを受けるまでは素材の artifact を作りません。過去の小さなメタデータ artifact は使えません。

## 今の Simulator の固定先は CLI の検証に通らない

固定している Simulator `3db2a08c` は、AWS CLI 2.23.6 が `s3api put-public-access-block` に標準で付ける CRC64NVME のチェックサムを受け付けず、`NotImplemented` を返します。`--checksum-algorithm CRC32` を付ければ成功しますが、参加者に求める操作ではありません。この固定先の候補は、手順 4 の CLI の検証で止まります。素材を承認する前に、このチェックサムに対応した Simulator のコミットへ固定先を更新してください。

この失敗は、通常の Linux で AWS 公式配布版の CLI を使って確かめました。ゲストの Debian パッケージ版の CLI では未確認です。

## 組み立てる環境とプレイする環境を分ける

1. 通常の main CI と同じ Ubuntu 24.04 の Python、zlib、Node の組み合わせを使い、[候補の用意](./arm64-practice-candidate.md)に沿ってレビュー済みのファイルから一度だけアーカイブを作る。ブラウザーの検証用 npm lock は Playwright 1.62.0 と Wrangler 4.173.1、およびすべての配下パッケージの SHA-512 を固定する。Lock と両ホスト用の Chromium ツリーのダイジェストも、検証より前に別経路で承認する。バージョンの範囲を解決して、結果をそのまま承認値にすることはしない。
2. 同じ実行回の Ubuntu 22.04 x86-64 と Ubuntu 22.04 ARM64 で、同一の封印済みアーカイブを展開する。ホストの CPU と Chromium の実行環境を確認したうえで、それぞれのゲストで `uname -m` が `aarch64`、Debian のアーキテクチャが `arm64` であることを確認する。AWS CLI はゲストの Debian パッケージの `/usr/bin/aws` を使う。zlib の版や環境が違っても、読み直す側で圧縮ファイルを作り直す必要はない。アーカイブの SHA-256、配布マニフェスト、対応ソース、ディスク全体の SHA-256、packager とビルド元の Git を確認する。
3. 既存の固定済み 32 ビット版を、通常の Pages の手順で同じように準備する。通常の Pages ビルドのスクリプトは変更しない。検証専用の取得処理が、通常と同じ固定 URL、SHA-256、サイズ、展開・コンソール作成手順を使っていることを実行前に照合する。その上で、展開した 64 ビット版を本番と同じ `stageKeepItColdProduction` で配置する。別の候補用ゲーム画面や、差し替えた Functions は使わない。
4. `wrangler pages dev`、本物の Pages Function、テスト用のローカル HTTPS 入口を、ループバックしかないネットワーク名前空間で動かす。Chromium は管理者ではなく通常ユーザーとサンドボックスで動かす。HTTPS で返る隔離ヘッダー、選ばれた配布パス、実際の JS のハッシュ、ディスクの境界をまたぐ 206 の応答を確認する。それから通常の画面で復旧し、部分修正ではクリアしないこと、クリア表示、設定の読み戻し、再挑戦の初期化まで確認する。クリアの後には、参加者の AWS CLI で、追加のオプションを付けずに S3 の公開ブロック、IAM キーの状態、Lambda のコードを変更し、保存されたことも確認する。起動だけ、過去の QA、別のアーカイブでは代用しない。
5. x86-64 ジョブは確認結果の識別情報だけを後続へ渡し、artifact は作らない。ARM64 ジョブは同じ実行回・承認・アーカイブの x86-64 の成功を確認する。両方で完了した場合だけ、元のレビュー対象ファイルを取り出して、[main CI の候補作成ジョブ](./arm64-practice-producer.md)に渡す。素材に含めた検証用 npm lock、展開した Pages、ブラウザーの一時ファイル、アーカイブそのものはこの artifact に入れない。

## メンテナーが明示的に用意するもの

以下の素材作成ワークフロー、承認、設定はこの変更には含まれません。実行したことにもしていません。

- 保護された main の同じ packager commit にある `.github/workflows/arm64-practice-materials.yml`。Ubuntu 24.04 で全部の素材を確認し、読み取り権限だけで [組み立て](#ローカルで組み立てる)を実行する、別途レビュー済みの手動実行ワークフローである。`Assemble reviewed public materials` というジョブに、`Retain the approved public sealed materials` という唯一のアップロードステップを置き、`keep-it-cold-arm64-sealed-materials` を残す。アップロードするのは下の 3 項目のファイルに限る。
- Environment `keep-it-cold-arm64-public-material-bridge`。main のみに制限し、独立した承認者を設定する。自己承認と保護ルールのバイパスは認めない。同名 Environment の存在だけでは設定済みとは扱わない。
- Environment に、事前に承認した JSON とその SHA-256 を `ARM64_CANDIDATE_INPUTS_APPROVAL` と `ARM64_CANDIDATE_INPUTS_APPROVAL_SHA256` として登録する。ここに記録するのは公開可能なハッシュ、サイズ、実行 ID に限る。同じファイルから事後計算して承認を置き換えない。
- 素材が揃ったときだけ、リポジトリ変数 `ARM64_CANDIDATE_INPUTS_MAIN_SHA` に同じ main のコミット SHA を設定する。変数が空、古い、別のブランチの場合は動かない。実行途中に main が変わった場合も、アップロード直前の再確認で停止する。GitHub が公開する origin は run 単位に限られる。ジョブ単位の artifact 署名の代わりにはならない。
- 通常の CI の `gh actions-lock --verify --no-interactive` を通した後に有効化する。文書とローカル契約テストは、hosted Actions、ブラウザー実機、公開ドメイン、immutable release 設定を検証するものではない。

JSON の `format` は `1`、`scope` は `sealed-arm64-public-materials-only`、`redistribution` は `independently-reviewed-public-actions-artifacts` です。`packagerCommit` と `packagerTree`、`baseRecipeReviewSha256`、`toolsLockSha256`、ARM64 の `chromiumTreeSha256`、x86-64 の `chromiumX64TreeSha256` を指定します。Chromium の各ツリーは別々に計測し、個別に承認します。`expected` は既存の候補 receipt の `bytes`、`sha256`、`manifestSha256`、`reviewSha256` です。`material` には GitHub が発行した `runId`、`runAttempt`、`jobId`、`artifactId` と、素材作成ワークフローの `workflowGitBlob`、Actions が保管した ZIP の `bytes` と `sha256` を指定します。承認 JSON は、それ自身が固定する Git コミットや artifact には含めません。ブラウザーとは別の読み取り専用の場所に保存し、後続の各手順で保護された Environment の固定 SHA-256 と照合します。保護された承認値を後からファイル自身で計算し直すことはありません。

素材取得 ZIP に置くのは `keep-it-cold-arm64.tar.gz`、`review.json`、`browser-package-lock.json` の 3 項目だけです。取得先は明示的に指定した同一リポジトリの成功済みの run と artifact です。ファイル URL の入力、任意 URL への認証転送、別の素材へのフォールバックはありません。リポジトリの token は API 読み取りだけに使い、署名付きアセット URL の取得先には渡しません。

アップロードの直前には、レビュー対象の出力を全件数え直し、全ファイルのハッシュと最終証拠を再検証します。このワークフローの唯一のアップロードは `keep-it-cold-arm64-reviewed-inputs` です。アップロード action の出力を同じ run の artifact ID、digest、サイズと照合し、アーカイブに入る最終証拠のハッシュと一緒に job summary に残します。ID とハッシュだけを公開するため、証明書、ログ、ダウンロード URL は出しません。その記録と正確な成功試行を独立レビューし、次の main CI 用の承認で固定します。保管した artifact は 7 日間で失効します。記録に失敗すると次の CI の承認には使えませんが、すでに保管した公開可能なバイトを自動で削除する処理はありません。

## ローカルで組み立てる

GitHub、Cloudflare、AWS の token がない状態で、レビュー済みの全入力と、ビルド元と packager の正確な Git オブジェクトをそろえて実行します。同じ完全な入力がないときはこのコマンドは成功しません。

```bash
python3 -I -B scripts/release/arm64-practice-bridge.py seal \
  "$INPUTS" "$REVIEW" "$INDEPENDENT_REVIEW_SHA256" \
  "$BROWSER_NPM_LOCK" "$INDEPENDENT_TOOLS_LOCK_SHA256" "$FRESH_SEALED_MATERIALS"
```

このコマンドは 3 ファイルをローカルに作るだけです。CLI だけでは公開権利や本番の動作を承認できません。Chromium の候補ツリーは、固定した Playwright が Jammy ARM64 にインストールした `chromium_headless_shell-NNNN` ディレクトリについて、次のコマンドで測れます。SHA-256 は、ツリーにある通常ファイルの相対パス、バイト数、ファイル SHA-256 を決まった順に記録した JSON に対して計算します。

```bash
python3 -I -B scripts/release/arm64-practice-bridge.py browser-tree "$CHROMIUM_DIRECTORY"
python3 -I -B scripts/release/arm64-practice-bridge-test.py
node --test scripts/release/arm64-practice-bridge/contract.test.mjs
```

ローカルテストが使うデータは検査用の小さい例で、実際の配布候補でも、上級編を通しプレイした証拠でもありません。

証跡には両方のジョブ ID、同じ実行回、同じアーカイブの SHA-256 が残ります。以前の ARM64 単独の結果や、別の実行回で成功した x86-64 ジョブは代用できません。片方だけが失敗した場合も、検証は最初のジョブから同じ実行回でやり直します。
