# 64 ビット上級編の配布候補を main CI で作る

このジョブは配布候補を GitHub Actions の artifact に保存するだけです。GitHub Release への公開、Pages の切り替え、本番の動作確認は行いません。既存の公開リクエストと切り替えの仕組みは別です。

## デフォルトでは動かない

通常の CI が成功した、保護された main への push だけが対象です。このジョブ自体は手動実行、PR、フォークでは動きません。リポジトリ変数 `ARM64_CANDIDATE_MAIN_SHA` が対象の Git コミットと一致しない限り実行されません。取得前と、検証後のアップロード直前に、現在の main の SHA を読み直します。途中で main が進んだと分かれば保存しません。GitHub の API 確認と artifact の保存は別操作で、両方をまとめて更新できません。

使い始めるには、メンテナーが次の設定と確認を別途行います。

- Environment `keep-it-cold-arm64-candidate` を明示的に用意し、main のみに制限する。独立した承認者を設定し、自己承認と保護ルールのバイパスは許可しない。同名の Environment が自動生成されただけでは使わない。
- 承認 JSON と、独立レビューで確定したその SHA-256 を、それぞれ Environment の `ARM64_CANDIDATE_APPROVAL` と `ARM64_CANDIDATE_APPROVAL_SHA256` として登録する。組織やリポジトリ共通の代替値は置かない。これらは配布物の識別情報で、認証情報、個人情報、社内情報は入れない。
- 必要な素材と同一候補の検証結果がすべてそろってから、対象コミットをリポジトリ変数に指定する。対象は既存の main push 実行である。後から指定する場合にも、元の main push と同じ SHA/ref の実行を使う。通常の手動実行で代用しない。[GitHub の再実行の仕様](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs)を参照。

承認 JSON をそれ自身が固定するコミットには入れません。コミットとその SHA-256 が相互に依存するのを避け、固定した後に別経路で承認します。入力 ZIP や出力 artifact にも承認 JSON は含めません。この変更は、これらの設定や承認を作成したものではありません。

## 必須の素材と同一候補の検証

メンテナーが別途構築・承認する素材取得用ワークフローは、同じリポジトリの main にある `.github/workflows/arm64-practice-candidate-inputs.yml` です。このワークフローの利用条件は[素材とブラウザーの検証手順](./arm64-practice-bridge.md)を参照してください。手動実行した同じ packager commit の成功済みの実行だけを受け付け、承認済みのワークフローの Git blob、実行・試行、ジョブ、artifact の出所とバイトを確認します。この仕組みを導入するまでは、通常 CI に別の取得先や手動素材を指定して進めることはできません。

事前に素材をそろえ、組み立て側で `arm64-practice-candidate.py build` を実行します。検証側はその候補を展開し、同じ実行回の x86-64 と ARM64 の Linux ホストで、Chromium から同じアーカイブの HTTPS 配信経路、隔離、通しプレイを確認します。どちらもゲストは Debian ARM64 です。元の小さい検証用 ZIP、起動だけの確認、模擬ファイル、別の SHA の候補は不可です。完成したアーカイブのハッシュは、アーカイブに入れない別の観測記録で固定します。

素材取得用ジョブ `Qualify sealed ARM64 candidate` では、次の各ステップが同一の GitHub 管理の Ubuntu 22.04 ARM 実行環境で成功している必要があります。固定した実行回の API と実際のランナーを照合します。同じ実行回に、別の `Verify sealed ARM64 candidate on x86-64` ジョブの成功も必要です。そのジョブは `ubuntu-22.04` で実行し、artifact を作りません。ARM64 単独の過去の証跡は利用しません。

- `Verify final packaged archive from scratch`
- `Verify the complete defensive flow against the sealed candidate in hosted Chromium`
- `Retain only the independently reviewed public inputs and final proof`
- `Record exact approved bridge artifact identity`

素材 artifact `keep-it-cold-arm64-reviewed-inputs` の ZIP に置くのは次の通常ファイルだけです。

- `review.json`: [通常の候補組み立て手順](./arm64-practice-candidate.md)の独立したソースレビュー。公開可能なデータだけを記載する。
- `final-candidate-proof.json`: `format: 2`、`scope: sealed-arm64-defensive-proof-only`、リポジトリ名 `repository`、数値の `runId`、`runAttempt`、ARM64 の `jobId`、x86-64 の `x64JobId`、`x64Runner: ubuntu-22.04`、`workflowGitBlob`、`packagerCommit` と `packagerTree`、`runner: ubuntu-22.04-arm`、`conclusion: success`、`checks`（`actual-routed-https-responses-and-isolation`、`cold-expanded-exact-archive`、`complete-defensive-browser-journey` をこの順序）、後述の `expected` と同一の `candidate`、`releaseReady: false`。ログや一時証明書、セッション、認証情報は含めません。
- `inputs/` 以下に `review.json` が列挙するファイルだけ。別のファイル、シンボリックリンク、ディレクトリ用の ZIP エントリは入れない。素材取得で使った一時ファイルは対象外とする。

承認 JSON の項目は `format: 1`、`scope: reviewed-arm64-main-candidate-only`、`packagerCommit` と `packagerTree`、`baseRecipeReviewSha256`、`finalProofSha256`、`bridge`（数値の `runId`、`runAttempt`、`jobId`、`x64JobId`、`artifactId`、`workflowGitBlob`、GitHub が記録した ZIP の `bytes` と `sha256`）、`expected`（候補の `bytes`、`sha256`、`manifestSha256`、ソースレビューの `reviewSha256`）です。候補 artifact ID はまだ存在しないため、ここには書きません。

CI では一時ディレクトリに素材を取り出し、既存の検証器で再組み立てします。元のプロダクトの正確な Git オブジェクトもローカルに必要です。同じアーカイブに再現できない場合にハッシュを登録し直すことはせず、その理由を確認してください。出力は `keep-it-cold-arm64-candidate` という artifact の `keep-it-cold-arm64.tar.gz` 一個だけです。デフォルトの無効状態、入力不足、検証の失敗のいずれでも出力のアップロードはありません。

## ローカルでの読み取り専用リハーサル

```bash
python3 -I -B scripts/release/arm64-practice-producer-test.py
python3 -I -B scripts/release/arm64-practice-producer.py offline \
  "$VERIFIED_INPUT_ZIP" "$FRESH_OUTPUT" \
  --approval "$DETACHED_APPROVAL" --approval-sha256 "$INDEPENDENT_APPROVAL_SHA256"
```

GitHub トークンを読み込ませない状態で実行します。ローカルの結果は公開リクエストの CI artifact の代わりには使えません。
