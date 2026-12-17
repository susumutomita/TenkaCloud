# Keep It Cold 上級編の ARM64 版を配布する

32 ビット版は既存の手順のままです。64 ビット版の配布候補を作る処理、GitHub Releases で配る処理、Pages で使い始める処理を分けます。この変更では公開先を切り替えません。

1. [配布候補の組み立て手順](./arm64-practice-candidate.md)に従います。実ブラウザーの動作確認と対応ソースの確認は、アップロードの前に行います。
2. `main` への push で正常終了したこのリポジトリの `ci.yml` から、`keep-it-cold-arm64-candidate` という Actions artifact を取得します。ZIP に入れるファイルは `keep-it-cold-arm64.tar.gz` だけです。この名前でアップロードするジョブは、この公開処理には含まれていません。
3. `arm64-practice-release-request.example.json` を `arm64-practice-release-request.json` にコピーします。run ID、コミット、artifact ID、ZIP のサイズと SHA-256 を記録し、候補の組み立てで得た `expected` を使って別の PR にします。ZIP の値は GitHub の artifact メタデータとも一致させます。検証用のファイルや 32 ビット版の値で埋めないでください。
4. PR で実物の ZIP、配布アーカイブ、ファイル一覧、対応ソースのレビューを読み取り専用で照合します。アーカイブのコードは実行しません。必須 CI がすべて成功した `main` への push だけが、確定したリクエストで公開できます。公開タグとアセット名には tar.gz 全体の SHA-256 を使い、添付の上書きや最新リリースの変更はしません。
5. 公開結果が immutable であることを確認し、認証情報なしで公開 URL から取得してハッシュを照合します。その後、別の PR で Pages を切り替えます。切り替えの PR に新しい配布リクエストを混ぜないでください。

公開ステップが変更を行うには、GitHub のリポジトリ設定でリリースに変更不可の設定が有効だと確認できることが必要です。
[GitHub の設定確認 API](https://docs.github.com/en/rest/repos/repos#check-if-immutable-releases-are-enabled-for-a-repository) には Administration の読み取り権限が必要で、ワークフローの `permissions` には指定できません。
通常のジョブトークンでこの読み取りが拒否される場合、PR での配布物の検証が成功しても公開は始まりません。設定変更や権限追加はここでは行いません。
古いリリースが変更不可だったことは、現在の設定の証明にはなりません。

配布候補の検査には最大で約 3.1 GiB の空き容量が必要です。
ZIP を保存して展開し、ZIP を削除してから、アーカイブと展開後のファイルを検査します。
公開 URL の確認ではハッシュを取りながら読み出し、もう 1 つのアーカイブは保存しません。
Pages では ARM64 配布ファイルを配置する作業領域が別途必要です。

リクエストファイルがない限り、公開ジョブは実行されず、既存の公開物と Pages 設定には影響しません。
