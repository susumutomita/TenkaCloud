# Rust への移行の対応台帳

[Issue #3650](https://github.com/susumutomita/TenkaCloud/issues/3650) の P0 が求める台帳です。
機能ごとに、現行の入口、Rust の実装、確認したテスト、未対応時の表示、残っている判断をまとめます。

**この台帳はまだ承認されていません。** 表の「区分」は実装者の提案です。
承認者の欄は、担当者が内容を確かめてから記入してください。承認されるまで、旧方式を削除しません。

- 維持: 利用者から見た結果が変わらない。
- 同等の代替: 手段は変わるが、同じ目的を果たせる。
- 対象外・要承認: 移していない。または結果が変わる。承認が必要。

## 実行環境と書き込みの所有者

| 環境 | 実装 | データの正本 | この変更での扱い |
| --- | --- | --- | --- |
| ローカル | 1 つの実行ファイル `tenkacloud`([`rust/`](../../rust/README.md)) | SQLite(スキーマは変更前と同じ) | TypeScript のホストを置き換える |
| 共有サービス | 同じ処理を Cloudflare Workers で動かす | Turso などの libSQL。1 つの DB を組織 ID で分ける | 新しく追加する |
| 旧 AWS 開催 | `infrastructure/` の Lambda | DynamoDB または Turso | 変更しない。新しい機能も足さない |

1 つの大会を書き込むホストは、常に 1 つです。ローカルでは、起動中のプロセスが
データディレクトリを所有します。共有サービスでは、組織ごとの貸し出し(30 秒の lease)で
未完了の作業を 1 つのプロセスに限ります。旧 AWS 開催の大会は移しません。
開催中の大会は、開催を始めた方式で最後まで進めてください。

画面は変更前と同じ React アプリです。ビルドした画面のファイルは実行ファイルに含まれます。
利用者の端末に Git、Node.js、Bun、Rust は不要です。Docker は Docker 演習にだけ必要です。

## 領域ごとの対応

「確認」の列は、`rust/crates/` にある自動テストの名前です。
特に書いていない限り、同じ処理がローカルと共有サービスの両方で動きます。

### 主催者と競技者

| 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- |
| 運営画面と参加者画面、別々のログイン境界 | `each_listener_refuses_the_other_role`、`a_session_serves_its_own_page_only` | 維持 | 未 |
| チームキーの再発行で旧セッションを止める | `teams_and_events_cannot_reach_each_other`、`handoffs_are_one_use_private_and_revoked_by_key_rotation` | 維持 | 未 |
| 開催者キーとセッションの失効 | `sessions_can_be_revoked_expire_and_guessing_is_limited`、`another_terminal_rotates_the_key_and_stops_the_host` | 維持 | 未 |
| ロールによる閲覧・操作の制限 | `people_get_exactly_what_they_were_invited_to` | 同等の代替(Cognito のロールから、組織の所属と OIDC へ) | 未 |

### 開催とスケジュール

| ID | 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- | --- |
| EV-01 | 大会の作成、詳細、開催中の表示 | `a_competition_runs_from_creation_to_teardown`、`an_event_that_cannot_be_played_is_refused_at_its_creation` | 維持 | 未 |
| EV-02 | `PATCH /events/:eventId/schedule` | `a_schedule_is_checked_as_a_whole_and_follows_the_host_clock`、`an_order_in_which_nobody_could_play_is_refused` | 維持。ローカルの予約展開と予約撤収は、変更前と同じく 422 | 未 |
| EV-03 | 手動と予約の一括展開 | `an_event_is_deployed_started_ended_and_removed_at_its_times` | 同等の代替(EventBridge から Cron Triggers へ) | 未 |
| EV-04 | 受付の永続化と失敗の記録 | `a_deployment_goes_on_where_another_process_stopped`、`one_environment_can_fail_be_retried_stopped_and_restarted` | 維持 | 未 |
| EV-05 | 外部の展開エンジンと進捗 | `a_failed_creation_is_reported_and_its_stack_is_still_removed`、`deployment_logs_come_only_from_the_teams_own_stack` | 同等の代替(CodeBuild 経路はない) | 未 |
| EV-06 | 終状態と画面の意味 | `a_locked_or_ended_event_takes_no_more_answers_and_keeps_its_history` | 維持 | 未 |
| OPS-01 | 予約の再編集と古いタイマー | `an_event_is_deployed_started_ended_and_removed_at_its_times` | 維持。予約は DB の現在値だけを読むので、古い通知は存在しない | 未 |
| OPS-02 | 受付直後、外部の受理直後、結果の受信前の停止 | `a_deployment_goes_on_where_another_process_stopped`、`a_removal_goes_on_where_another_process_stopped`、`a_stack_that_finished_while_the_host_was_down_is_retried` | 維持 | 未 |
| OPS-03 | 展開の上限に達した状態での参加 | `every_minute_is_scored_once_while_processes_take_turns`、負荷試験 | 維持 | 未 |
| OPS-04 | 一部失敗の再実行と撤収の結果不明 | `a_stack_without_its_flag_fails_and_a_retry_replaces_it`、`recovery_refuses_a_stack_that_changed_owner_or_disappeared` | 維持 | 未 |
| OPS-05 | 凍結、ロック、終了の区別 | `a_freeze_hides_late_scores_and_the_end_publishes_them`、`a_locked_or_ended_event_takes_no_more_answers_and_keeps_its_history` | 維持 | 未 |
| OPS-06 | 繰り返し演習の取消と復旧の確認 | `a_disruption_runs_and_reverts_with_the_command_role_only` | 維持 | 未 |

### 問題パック

| ID | 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- | --- |
| CAT-01 | 複数の取得元から同じ固定版を選ぶ | `several_sources_form_one_catalog_and_equal_input_gives_an_equal_selection`、`projections_are_byte_identical` | 維持 | 未 |
| CAT-02 | 重複、破損、中断は採用しない | `nothing_invalid_replaces_an_accepted_selection`、`a_changed_snapshot_or_selection_is_refused` | 維持 | 未 |
| CAT-03 | 開催中にカタログが変わっても旧版で続ける | `a_branch_is_resolved_again_and_older_editions_stay_available`、`a_restarted_host_keeps_scores_sessions_and_runtimes` | 維持 | 未 |
| CAT-04 | 正答や運営項目を公開しない | `a_catalog_keeps_no_answer_and_accepts_only_fixed_judgements`、`an_organization_cannot_be_reached_through_another_one` | 維持。共有サービスのカタログは全組織で 1 つ | 未 |
| CAT-05 | 実行できない問題は理由を示す | `a_battle_is_offered_only_with_a_configured_runtime`、`a_problem_without_a_pinned_catalog_gets_no_internet` | 維持 | 未 |

共有サービスは Docker 演習に対応しません。選べない問題の名前と理由を、主催者の問題一覧に表示します
(`an_organizer_reads_why_a_problem_cannot_be_chosen`)。

### 参加者のアクセスと外部プロバイダー

| 対象 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- |
| AWS のコンソールと CLI 認証情報 | `a_participants_session_is_narrow_and_ends_with_the_event`、`only_the_viewer_role_of_the_teams_own_stack_is_assumed` | 維持。セッションポリシーで権限をさらに絞る | 未 |
| 同じアカウントを使うチーム同士の分離 | `teams_sharing_an_account_see_and_open_only_their_own_server` | 維持 | 未 |
| Simulator | `a_binding_that_does_not_match_fails_before_any_request`、`a_command_goes_to_and_is_found_in_its_own_simulator_only` | 維持。実 AWS へは切り替えない | 未 |
| 競技者アカウントの登録と一括登録 | `a_list_of_accounts_says_what_became_of_every_entry`、`an_account_stays_as_long_as_an_event_uses_it` | 維持 | 未 |
| Google Cloud、Azure、さくらのクラウド、複合問題 | なし | 対象外・要承認。旧 AWS 開催にだけ残る。共有サービスでは、選べない問題の名前と理由を主催者に示す | 未 |

### 問題デプロイ

| 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- |
| Docker 演習の作成、一時停止、再開、撤収 | `an_environment_is_retained_guarded_started_verified_and_removed`、`a_failed_start_removes_what_it_created` | 維持 | 未 |
| チーム間のネットワーク分離 | `one_teams_start_waits_for_no_other_and_never_shares_its_addresses`、`a_failed_family_never_admits_and_keeps_the_installed_drops` | 維持 | 未 |
| 外部通信の承認 | `only_a_declared_request_of_the_pinned_problem_is_approved`、`approved_destinations_get_exact_tuples_and_nothing_else` | 維持 | 未 |
| CloudFormation 演習 | `each_team_gets_its_own_stack_which_is_removed_again`、`a_stack_of_someone_else_is_neither_scored_nor_deleted` | 維持 | 未 |
| ExternalId の必須化 | `the_external_id_is_one_private_file_and_every_role_requires_it`、`each_organization_deploys_with_an_external_id_of_its_own` | 維持 | 未 |
| 自分のマシンのアプリを使う問題 | `an_application_folder_becomes_a_judged_problem_with_every_stack` | 維持。ローカルだけ | 未 |

### 採点と競技

| 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- |
| 同時提出と再送で二重に加点しない | `concurrent_submissions_award_a_flag_once_and_only_to_its_own_team`、`one_answer_scores_once_however_many_processes_take_it` | 維持 | 未 |
| 減点、ヒント、複数フラグ | `penalties_hints_and_awards_add_up_and_a_solved_problem_is_settled`、`a_step_is_worth_what_it_declares_and_opens_only_its_own_explanation` | 維持 | 未 |
| 定期採点 | `a_registered_server_scores_every_minute_through_its_own_guest`、`every_minute_is_scored_once_while_processes_take_turns` | 維持 | 未 |
| Battle | `a_battle_keeps_every_move_and_every_tick_that_anybody_saw`、`a_changed_bundle_is_refused` | 維持。新しい大会では Rust 側のバンドラーを使う | 未 |
| 部門ごとの順位と復旧の判定 | `every_division_has_a_ranking_of_its_own`、`an_outage_a_short_recovery_and_a_gap_are_no_recovery` | 維持 | 未 |
| 途中で状態が変わった提出 | `an_environment_that_went_away_during_a_check_awards_nothing` | 維持 | 未 |
| 提出式と自己申告の問題 | `an_answer_counts_once_and_a_report_is_marked_as_the_teams_own` | 維持 | 未 |

### 学習と進行

| 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- |
| 前提問題のゲート、チーム別の例外、ボーナス | `a_locked_problem_opens_for_the_team_that_completed_its_gate_only`、`a_team_can_be_let_through_and_a_gate_can_pay_nothing` | 維持 | 未 |
| 判定中に未解放になった問題 | `a_problem_that_was_locked_during_a_check_awards_and_reveals_nothing` | 維持 | 未 |
| MCP | `an_agent_plays_for_its_own_team_and_leaves_no_secret_in_the_audit` | 維持 | 未 |
| AI エージェントの部門とキー | `people_of_the_ai_division_watch_and_only_its_agent_operates_during_play` | 維持 | 未 |

### レッドチームと障害演習

| 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- |
| 宣言済みの演習だけを対象に実行する | `a_disruption_may_only_run_commands_on_its_own_server`、`a_disruption_runs_and_reverts_with_the_command_role_only` | 維持 | 未 |
| `lambda-invoke` と `cfn-stack-update` | なし | 対象外・要承認。実行前に理由を示して拒否する | 未 |

### 運用と連携

| 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- |
| 1 つのプロセスによる所有と再起動 | `state_is_private_and_has_one_writer`、`a_restart_keeps_teams_credentials_scores_receipts_and_runtimes` | 維持 | 未 |
| 履歴の消去 | `a_confirmed_clear_removes_history_and_environments_and_keeps_organizer_access` | 維持 | 未 |
| CTFd との連携 | `ctfd_scores_its_own_events_through_a_trusted_connection_only` | 維持。ローカルだけ | 未 |
| 組織単位のバックアップ、復元、移動、削除 | `a_restored_organization_is_what_was_exported_for_whoever_knew_the_deleted_one`、`an_organization_moves_to_another_database_and_is_never_served_in_both` | 新規 | 未 |
| 操作の履歴 | `nothing_secret_or_personal_is_stored` | 同等の代替。最新の 10,000 件を残す | 未 |

### 企業向けの認証(分冊 3)

| ID | 確認 | 残っていること | 承認者 |
| --- | --- | --- | --- |
| SEC-01 | `behind_access_nothing_is_served_without_it`、`keys_open_nothing_where_people_sign_in` | 実際の Cloudflare Access での 100 人の同時参加 | 未 |
| SEC-02 | `two_companies_never_meet`、`another_host_sees_every_committed_row_and_no_other_organization` | なし | 未 |
| SEC-03 | `one_person_is_shown_out_and_the_others_go_on`、`whoever_is_shown_out_gets_no_more_access_to_the_cloud` | 発行済みの AWS セッションは、期限まで使える | 未 |
| SEC-04 | `a_service_for_companies_is_closed_until_a_provider_is_registered`、`the_published_examples_are_checked_as_their_authors_meant` | 実際の IdP での確認 | 未 |
| SEC-05 | `an_outage_of_one_provider_stops_new_sign_ins_there_only`、`a_guesser_closes_the_door_for_newcomers_at_their_address_only` | なし | 未 |
| SEC-06 | `nothing_secret_or_personal_is_stored` | なし | 未 |

### 常設の暗号バトルと SaaS の開催(分冊 4)

| 受け入れ | 状態 | 確認 | 承認者 |
| --- | --- | --- | --- |
| （1） 開催日時なしで遊べる常設枠 | 実装済み。`cloud deploy --practice-seats` で開く。Cryptography Battle を 1 人で遊ぶ。遊べる時間は、枠の準備が終わった時から数える | `anybody_plays_alone_for_a_while_and_leaves_nothing_behind`、`deleted_rows_are_forgotten_once_they_are_many` | 未 |
| （2） 主催者だけが大会を作る | 実装済み | `people_get_exactly_what_they_were_invited_to` | 未 |
| （3） 開始前は提出とアクセスができない | 実装済み | `a_competition_runs_from_creation_to_teardown` | 未 |
| （4） 100 名の同時入場で漏れない | 実装済み | `two_companies_never_meet`、負荷試験 | 未 |
| （5） 一部が未準備なら始めない | 実装済み | `an_event_that_is_not_ready_at_its_start_waits_for_its_organizer` | 未 |
| （6） 延期や再配信で二重に動かない | 実装済み | `an_event_is_deployed_started_ended_and_removed_at_its_times` | 未 |
| （7） 終了、採点の確定、削除を区別する | 実装済み | `a_removal_that_was_refused_at_its_time_says_why_and_is_tried_again` | 未 |
| （8） 未承認の実クラウドを起動しない | 実装済み(サービスの運営者が接続した AWS だけを使う)。組織ごとの予算はない | `a_real_aws_stack_of_an_older_revision_is_never_touched` | 未 |

### 非機能の受け入れ

| ID | 自動化した確認 | 残っていること | 承認者 |
| --- | --- | --- | --- |
| N-01 100 人の負荷 | 負荷試験(20 チーム、100 セッション、および 50 人 × 2 組織)。結果は「負荷と費用の記録」 | 実際の Workers と Turso での測定 | 未 |
| N-02 正しさと可用性 | `one_answer_scores_once_however_many_processes_take_it`、`a_lost_answer_is_neither_repeated_nor_forgotten`、`every_minute_is_scored_once_while_processes_take_turns` | なし | 未 |
| N-03 応答時間 | 負荷試験の p95 | 実際のネットワークでの測定 | 未 |
| N-04 過負荷 | `guessing_is_slowed_down_for_whoever_does_it`、`waiting_for_a_turn_is_not_the_endpoints_time` | 組織ごとの展開数の上限は、大会の環境数の上限だけ | 未 |
| N-05 費用 | 負荷試験での CPU 時間、DB の行数、転送量 | 実際の請求額と、旧 AWS 開催との比較 | 未 |
| N-06 運用 | `a_restart_keeps_teams_credentials_scores_receipts_and_runtimes`、`an_outage_of_one_provider_stops_new_sign_ins_there_only`、組織の書き出しと復元 | 運用担当者によるリハーサル | 未 |
| N-07 安全な展開 | `cloud deploy` は配備中の版を使う大会の Battle を残す。「切替と切戻し」の試験 | プレビュー環境での確認と、担当者の承認 | 未 |

## 利用者から見える違い

表の「維持」に含まれる、小さな違いです。どれも意図したものです。

### コマンドと起動

1. コマンドは `tenkacloud start`、`down`、`reset`、`clear`、`mcp`、`cloud`、`vpn-seal`。
   チェックアウトでは `make local`、`make down`、`make local-reset`、`make local-clear` も使える。
2. `make local` には Rust(rustup)が要る。配布した実行ファイルには要らない。
3. カタログは実行ファイルに含まれる。起動のたびには取得しない。
   `--no-build` を付けると、前回ビルドしたカタログで始まる。
4. `HTTP_PROXY` などを設定していても起動する。
5. 端末が閉じたとき(SIGHUP)は、安全に停止する。端末への表示に失敗しても、ホストは続く。
6. Simulator の更新確認に失敗した後は、「最新」と表示しない。
7. `runtime.compatibility` を満たさない問題は、起動時に拒否する。
8. 秘密のファイルを他人が読める場合は、エラーにする。`tenkacloud mcp --env-file` も同じ。
9. `make local`、`docker/host` のコンテナ、MCP は、すべて同じ実行ファイルを使う。
   npm の `start`、`bench:host`、`test:simulator-*`、`typecheck:host` などのスクリプトはなくなった。
10. Compose、`application.json`、`/verify` の応答などが不正なときの、エラーの文章が違う。
    Compose の独自タグは拒否する。
11. `/verify` の期限の 5 秒は、通信全体にかかる。
12. ホストが途中で停止した環境の片付けは、失敗ごとに 1 回だけ実行し、原因をまとめて記録する。

### 競技と画面

1. 新しい Battle のバンドルは Rust のバンドラーが作るため、digest が変わる。
   Battle のコードは、ファイル、ネットワーク、プロセス、タイマーを使えない。
2. 実行ファイルを更新すると、古い版の Battle の画面が使えない場合がある。画面にエラーを表示する。
   その大会は、古い実行ファイルで終える。
3. 独自カタログの問題が内蔵の問題と同じ ID のとき、図は内蔵のものを表示する。
   参加者用の画面を持つ Battle の別版は選べない。理由を表示する。
4. 毎分の採点は、`uptime` の記録 1 件にまとめる。
5. `battle-attacks` は、`uptime` が成功に戻ったときだけ復旧とみなす。
6. 他のチームの得点の推移では、複数フラグの問題の `hintId` を省く。
7. 複数フラグの問題のヒントも、参加者が開ける。
8. 採点の宣言が不正な問題は、理由を示して選べないようにする。
9. `microservice-migration-battle` は、1 つの大会に 1 つまでの Battle として数える。
10. 開催者のセッションの最終利用時刻は、1 分に 1 回だけ更新する。
11. 実在しない時刻や 2 回ある時刻(夏時間)は、入力画面で選び直しを求める。

### 共有サービスだけの扱い

1. 開始時刻に全チームの環境が準備できていないと、始めない。「開始保留」を表示し、主催者の操作を待つ。
2. 予約撤収は、開催中の大会を終えてから進む。拒否された操作は理由を表示し、毎分やり直す。
   `deployFiredAt` と `teardownFiredAt` は返さない。`deployAt` と `teardownAt` は `null` で取り消せる。
3. 参加者の AWS の権限は、セッションポリシーで絞る。CLI の期限は、鍵の期限と大会の終了の早い方。
4. 実 AWS では、`/portal/me` の `deployLog` は空。ログは `portal/me/deploy-logs` で取得する。
5. AWS の問題は、サービスごとに 1 つのリージョンへ展開する。
6. 確定できたか分からない書き込みは、503 `outcome_unknown` を返す。成功とは表示しない。
7. Battle の状態が大きすぎるときは、507 `state_over_budget` を返す。
8. 認証の試行は、1 つのアドレスにつき 1 分 10 回まで。正しい鍵を持つ人は締め出さない。
9. 組織を閉じると 503 `organization_closed` を返す。削除した組織の名前は、復元以外では使えない。
10. チームの参加コードとエージェントの鍵は、暗号化して保存する。
11. IdP を使う組織では、人が使う MCP クライアントはサインインできない。AI エージェントの鍵は使える。
12. 参加者への招待は、招待されたチームへの直接の参加になる。
13. 操作の履歴に、Battle の操作は含まない。
14. `cloud deploy` は、いまより弱い保護への変更を拒否する。変えるときは `--drop-protection` を付ける。
15. カタログは、すべての組織で 1 つ。
16. `practice` という名前の組織は、「今すぐ遊ぶ」だけが使う。主催者はいない。

## 移していない機能

旧 AWS 開催の次の API は、Rust の API にありません。使う画面も、共有サービスでは表示しません。

| 機能 | 理由 | 代わりの方法 |
| --- | --- | --- |
| `/deployments` の一覧、再試行、スタックの進捗 | 大会の詳細が同じ内容を返す | `/events/:id` とその操作 |
| `/problems/:id/deploy` と `/problems/:id/deployments` | 大会に属さない展開をしない | 1 チームの大会を作る |
| `/events/:id/problems/:pid/coordination/reset` | 進行中の Battle の状態を消す操作で、履歴が残らない | 新しい大会を作る |
| `/portal/me/cast-event`、`/portal/me/event-inbox` | 使う画面がない | なし |
| `/admin/capacity` | DynamoDB の容量の設定。Turso にはない | なし |
| `/admin/users`、`/admin/tenant-saml-config` | Cognito の利用者と SAML の設定 | 組織のメンバーと OIDC |
| `/admin/team-cloud-credentials` | 複合問題と他のクラウドの接続 | なし。旧 AWS 開催を使う |
| `.well-known/oauth-protected-resource/mcp` | Cognito による MCP の認可 | チームの鍵 |
| 採点の `attack-detection`、得点の `effect`、演習の `lambda-invoke` と `cfn-stack-update` | 使う問題がカタログにない | なし。問題に理由を表示する |

## 切替と切戻し

### 確認した範囲

同じデータディレクトリを、変更前の TypeScript のホストと Rust のホストで交互に使いました。
Cryptography Battle と Docker 演習 `sqli-demo` を片方で開始し、停止してから、もう片方で再開しました。
得点、参加コード、起動中のコンテナ、同じフラグを引き継ぎ、撤収と消去まで完了しました。
両方向で確認しています。

Simulator の環境とアプリの問題を使った交互の試験は、していません。

### 切替の手順

1. 開催中の大会を終え、`make down` で停止する。
2. `.tenkacloud/host` をコピーして保存する。
3. 新しい版を取得し、`make local` で起動する。過去の大会と得点が見えることを確かめる。
4. リハーサル用の大会を 1 つ、作成から撤収まで進める。

### 切戻しの条件と手順

次のどれかに当てはまるときは、切り戻します。

- 過去の大会、得点、参加コードのどれかが見えない。
- 同じ提出の採点が、変更前と違う。
- 撤収した環境のコンテナやネットワークが残る。

`make down` で停止し、変更前の版をチェックアウトして起動します。
データベースのスキーマは同じなので、データの変換は要りません。
切替後に起きた変更を捨てるときだけ、手順 2 のコピーに戻します。

### 旧 AWS 開催を削除する条件

1. この台帳を担当者が承認する。
2. 実際の Cloudflare、Turso、AWS で、旧方式と同じ大会を開き、得点と権限を比べる。
3. 旧方式で配備したすべての環境を、`make destroy` で撤収する。
