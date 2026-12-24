# TenkaCloud の作業ルール

本体はこのリポジトリ、問題は主催者が明示選択して取得した不変 snapshot が正本です。`problems/` は生成された build 用ビューです。
カタログ変更時は[取得元の仕様・正式 schema・例・検証コマンド](./apps/developer-portal/src/app/developers/docs/operate/use-existing-pack/page.ja.mdx#catalog-source-schema)を先に確認してください。
構成と担当コードは[開発者マニュアル](./apps/developer-portal/src/app/developers/docs/manual/developer/page.ja.mdx)を、必要な範囲だけ参照してください。

## 進め方

- 依頼・Issue と既存コード・テストから、何ができれば完了かを確認する。履歴で分かることは調べる。
- 新しい処理・テーブル・権限・設定を足す前に、使える既存実装を探す。
- 手順は作業に合わせる。専用計画書、固定の役割分担・人数、TDD の順序は必須ではない。複雑な境界や移行だけ、独立した検証を検討する。
- 1 つの動作に必要な画面・API・基盤の変更をまとめ、利用者が結果を確認できる状態にする。

## 守ること

- host の大会・チーム分離、開催者と参加者の認証、必須の `ExternalId`、必要最小限の IAM 権限を保つ。例外は 1 つだけ。主催者が `--lan --unsafe-lan --unsafe-docker-lan` を明示したときは、新しい大会の Docker 演習でチーム間のネットワーク分離を外してよい。認証とデータの分離は外さない。
- アプリの実行ロールへ `AdministratorAccess` を付けない。`competitor-bootstrap.yaml` の競技者アカウント初期設定と、利用者が確認して実行する標準 CDK bootstrap の CloudFormation 実行ロールは例外。既存 `CDKToolkit` の権限・信頼設定を勝手に書き換えない。
- HTTP API、SQLite / Turso / DynamoDB の保存形式、`runtime-config.json` の契約を変えるときは、保存側・配信側と利用側を同じ PR で確認する。
- 開催の処理は `rust/` を正本とし、ローカル開催(単一の実行ファイルと永続 SQLite)と共有サービス(Cloudflare Workers と Turso)で同じ処理を使う。`infrastructure/` の Lambda と Turso または DynamoDB による開催は、[移行の対応台帳](./docs/architecture/rust-migration-ledger.md)が承認されるまで残し、新しい機能は足さない。SaaS / SBT は戻さない。クラウドの正本をプロセス内の状態に置かず、未結線の機能を対応済みと案内しない。
- 配置先と所有するリソースを確認する。データが自動移行されると考えない。
- 破壊的操作、リリース、共有環境の変更、秘密情報へのアクセスは明示的な承認の範囲内で行う。
- テスト・型・lint・coverage・設定を、通すためだけに弱めない。規則自体が原因なら、根拠と回帰確認を伴って直す。
- エラーを空値・mock・黙った代替処理・偽の成功で隠さない。

## 完了の確認

- commit 前に `make before-commit` を通す。lint と dead-code に加え、変更したファイルに関係するテストだけを流す。全テストは CI の必須チェック `ci` が流す。手元で全テストを流すときは `make test` を使う。
- 変更点、実行した検証、未確認事項を報告する。実 AWS・実機・外部サービスでしかできない確認は merge の必須条件にせず、任意のイベントリハーサルとして記録する。未実施だけで開発 Issue を残さない。
