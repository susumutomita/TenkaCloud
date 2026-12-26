# Rust への移行の対応台帳

[Issue #3650](https://github.com/susumutomita/TenkaCloud/issues/3650) の P0 が求める台帳です。
機能ごとに、現行の入口、Rust の実装、確認したテスト、未対応時の表示、残っている判断をまとめます。

**2026-12-27 に、リポジトリの所有者がこの台帳の全体を承認しました。** 日付は日本時間です。
問題作成者用のコマンド(`pack test`、`pack verify-tutorial`、`pack deploy`、`pack destroy`)の行は、
先に 2026-12-25 に承認しています。

承認は、次の確認が済んでいないことを分かったうえでの判断です。済んだという記録ではありません。

- 実際の Cloudflare Workers と Turso での応答時間と請求額。[残っている確認](#残っている確認)を参照してください。
- 運用担当者による切替と復元のリハーサル。
- 表の「残っていること」の欄に書いた項目。

承認したあとで結果が変わる変更をするときは、その行の承認者を「未」に戻します。

- 維持: 利用者から見た結果が変わらない。
- 同等の代替: 手段は変わるが、同じ目的を果たせる。
- 対象外・要承認: 移していない。または結果が変わる。承認者の欄に、承認した人と日付を書く。

## 実行環境と書き込みの所有者

| 環境 | 実装 | データの正本 | この変更での扱い |
| --- | --- | --- | --- |
| ローカル | 1 つの実行ファイル `tenkacloud`([`rust/`](../../rust/README.md)) | SQLite(スキーマは変更前と同じ) | TypeScript のホストを置き換える |
| 共有サービス | 同じ処理を Cloudflare Workers で動かす。または `tenkacloud cloud serve` で、AWS、Google Cloud、Azure、自分のサーバーのプロセスとして動かす | Turso などの libSQL。1 つの DB を組織 ID で分ける | 新しく追加する |
| 旧 AWS 開催 | `infrastructure/` の Lambda | DynamoDB または Turso | 削除する。配置済みの環境とデータには触れない |

1 つの大会を書き込むホストは、常に 1 つです。ローカルでは、起動中のプロセスが
データディレクトリを所有します。共有サービスでは、組織ごとの貸し出し(30 秒の lease)で
未完了の作業を 1 つのプロセスに限ります。旧 AWS 開催の大会は移しません。
開催中の大会は、開催を始めた方式で最後まで進めてください。

主催者画面と参加者画面は Rust で書き直しました(「画面の書き直し」)。
どちらの画面のファイルも実行ファイルに含まれます。
利用者の端末に Git、Node.js、Bun、Rust は不要です。Docker は Docker 演習にだけ必要です。

以前の版が作った SQLite は、変更前のホストと同じ手順で、起動時に今のスキーマへ更新します。
更新できないときは何も変えません。使わなくなった主催者アカウントと SAML の記録は残り、ログインには使えません
(`an_older_database_keeps_its_records_and_ends_its_sessions`、`a_database_that_cannot_be_brought_up_to_date_stays_as_it_was`、`no_account_or_session_of_a_retired_sign_in_opens_the_console`)。

## 領域ごとの対応

「確認」の列は、`rust/crates/` にある自動テストの名前です。
特に書いていない限り、同じ処理がローカルと共有サービスの両方で動きます。

### 主催者と競技者

| 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- |
| 運営画面と参加者画面、別々のログイン境界 | `each_listener_refuses_the_other_role`、`a_session_serves_its_own_page_only` | 維持 | 所有者(2026-12-27) |
| チームキーの再発行で旧セッションを止める | `teams_and_events_cannot_reach_each_other`、`handoffs_are_one_use_private_and_revoked_by_key_rotation` | 維持 | 所有者(2026-12-27) |
| 開催者キーとセッションの失効 | `sessions_can_be_revoked_expire_and_guessing_is_limited`、`another_terminal_rotates_the_key_and_stops_the_host` | 維持 | 所有者(2026-12-27) |
| ロールによる閲覧・操作の制限 | `people_get_exactly_what_they_were_invited_to` | 同等の代替(Cognito のロールから、組織の所属と OIDC へ) | 所有者(2026-12-27) |

### 開催とスケジュール

| ID | 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- | --- |
| EV-01 | 大会の作成、詳細、開催中の表示 | `a_competition_runs_from_creation_to_teardown`、`an_event_that_cannot_be_played_is_refused_at_its_creation` | 維持 | 所有者(2026-12-27) |
| EV-02 | `PATCH /events/:eventId/schedule` | `a_schedule_is_checked_as_a_whole_and_follows_the_host_clock`、`an_order_in_which_nobody_could_play_is_refused` | 維持。ローカルの予約展開と予約撤収は、変更前と同じく 422 | 所有者(2026-12-27) |
| EV-03 | 手動と予約の一括展開 | `an_event_is_deployed_started_ended_and_removed_at_its_times` | 同等の代替(EventBridge から Cron Triggers へ) | 所有者(2026-12-27) |
| EV-04 | 受付の永続化と失敗の記録 | `a_deployment_goes_on_where_another_process_stopped`、`one_environment_can_fail_be_retried_stopped_and_restarted` | 維持 | 所有者(2026-12-27) |
| EV-05 | 外部の展開エンジンと進捗 | `a_failed_creation_is_reported_and_its_stack_is_still_removed`、`deployment_logs_come_only_from_the_teams_own_stack` | 同等の代替(CodeBuild 経路はない) | 所有者(2026-12-27) |
| EV-06 | 終状態と画面の意味 | `a_locked_or_ended_event_takes_no_more_answers_and_keeps_its_history` | 維持 | 所有者(2026-12-27) |
| OPS-01 | 予約の再編集と古いタイマー | `an_event_is_deployed_started_ended_and_removed_at_its_times` | 維持。予約は DB の現在値だけを読むので、古い通知は存在しない | 所有者(2026-12-27) |
| OPS-02 | 受付直後、外部の受理直後、結果の受信前の停止 | `a_deployment_goes_on_where_another_process_stopped`、`a_removal_goes_on_where_another_process_stopped`、`a_stack_that_finished_while_the_host_was_down_is_retried` | 維持 | 所有者(2026-12-27) |
| OPS-03 | 展開の上限に達した状態での参加 | `every_minute_is_scored_once_while_processes_take_turns`、負荷試験 | 維持 | 所有者(2026-12-27) |
| OPS-04 | 一部失敗の再実行と撤収の結果不明 | `a_stack_without_its_flag_fails_and_a_retry_replaces_it`、`recovery_refuses_a_stack_that_changed_owner_or_disappeared` | 維持 | 所有者(2026-12-27) |
| OPS-05 | 凍結、ロック、終了の区別 | `a_freeze_hides_late_scores_and_the_end_publishes_them`、`a_locked_or_ended_event_takes_no_more_answers_and_keeps_its_history` | 維持 | 所有者(2026-12-27) |
| OPS-06 | 繰り返し演習の取消と復旧の確認 | `a_disruption_runs_and_reverts_with_the_command_role_only` | 維持 | 所有者(2026-12-27) |

### 問題パック

| ID | 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- | --- |
| CAT-01 | 複数の取得元から同じ固定版を選ぶ | `several_sources_form_one_catalog_and_equal_input_gives_an_equal_selection`、`projections_are_byte_identical` | 維持 | 所有者(2026-12-27) |
| CAT-02 | 重複、破損、中断は採用しない | `nothing_invalid_replaces_an_accepted_selection`、`a_changed_snapshot_or_selection_is_refused` | 維持 | 所有者(2026-12-27) |
| CAT-03 | 開催中にカタログが変わっても旧版で続ける | `a_branch_is_resolved_again_and_older_editions_stay_available`、`a_restarted_host_keeps_scores_sessions_and_runtimes` | 維持 | 所有者(2026-12-27) |
| CAT-04 | 正答や運営項目を公開しない | `a_catalog_keeps_no_answer_and_accepts_only_fixed_judgements`、`an_organization_cannot_be_reached_through_another_one` | 維持。共有サービスのカタログは全組織で 1 つ | 所有者(2026-12-27) |
| CAT-05 | 実行できない問題は理由を示す | `a_battle_is_offered_only_with_machines`、`a_problem_without_a_pinned_catalog_gets_no_internet` | 維持 | 所有者(2026-12-27) |
| なし | 作問用の採点の試験 `tenkacloud-pack-test` | `a_flag_needs_its_output`、`an_address_answers_as_the_test_says`、`a_composite_problem_is_asked_at_its_own_targets`、`a_test_passes_only_if_everything_is_as_expected`、`nothing_to_judge_is_no_success`、`an_author_tests_the_scoring_of_a_problem_of_their_own` | 同等の代替。コマンドは `tenkacloud pack test`。違いは「開発用のコマンド」 | 所有者(2026-12-25) |
| なし | チュートリアルの最後の確認 | `the_tutorial_ends_with_a_problem_of_ones_own` | 維持。コマンドは `tenkacloud pack verify-tutorial` | 所有者(2026-12-25) |
| なし | 問題のテンプレートの試し配置と削除 | `an_author_deploys_updates_and_removes_a_problem`、`a_failed_creation_is_explained_and_made_again`、`a_stack_that_no_trial_made_stays_as_it_is`、`a_deletion_waits_for_nothing_that_is_under_way`、`a_problem_is_given_what_an_event_gives_it` | 同等の代替。違いは「開発用のコマンド」。実 AWS では未確認 | 所有者(2026-12-25) |
| なし | 作問用の `pack init` と `pack validate` | `an_author_creates_a_pack_and_finds_what_they_broke`、`a_manifest_is_told_everything_that_is_wrong_with_it`、`a_problem_is_told_everything_that_is_wrong_with_it` | 維持。旧実装と 22 個の正しいパックと壊れたパックで比べ、同じ場所を指摘した | 所有者(2026-12-27) |

共有サービスは Docker 演習に対応しません。ローカルのホストは、実際のクラウドが必要な問題に対応しません。
どちらも、選べない問題の名前と理由を、主催者の問題一覧に表示します
(`an_organizer_reads_why_a_problem_cannot_be_chosen`、`every_problem_that_can_be_scored_is_offered`)。

### 参加者のアクセスと外部プロバイダー

| 対象 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- |
| AWS のコンソールと CLI 認証情報 | `a_participants_session_is_narrow_and_ends_with_the_event`、`only_the_viewer_role_of_the_teams_own_stack_is_assumed` | 維持。セッションポリシーで権限をさらに絞る | 所有者(2026-12-27) |
| 同じアカウントを使うチーム同士の分離 | `teams_sharing_an_account_see_only_their_own_server`、`a_terminal_has_the_rights_of_its_own_team_only` | 維持 | 所有者(2026-12-27) |
| Simulator | `a_binding_that_does_not_match_fails_before_any_request`、`a_command_goes_to_and_is_found_in_its_own_simulator_only` | 維持。実 AWS へは切り替えない | 所有者(2026-12-27) |
| 実行ファイルに含まれる Simulator(ローカルのホストが使うもの。単独では `tenkacloud simulator`) | `a_participant_reads_the_answer_of_their_own_team_only`、`a_role_trusts_its_external_id_and_ends_with_its_stack`、`only_a_whole_and_recent_signature_counts`、`a_browser_gets_one_parameter_of_one_session`、`an_account_outlives_its_server_and_has_one_at_a_time`、`only_this_machine_by_its_own_address_is_answered`、`a_function_has_the_rights_of_its_own_role`、`a_participant_replaces_the_code`、`a_page_answers_whoever_knows_the_token`、`there_is_nothing_of_this_machine`、`functions_run_beside_each_other_and_end_with_the_simulator`、`an_sdk_finds_an_account_of_its_own_until_the_simulator_ends` | 同等の代替。Go の Simulator を取得して起動する処理はなくした。IAM ロール、STS、CloudFormation、Parameter Store、Run Command、Lambda(Python 3.12)、API Gateway のルート、VPC の EC2 だけがあり、`hello-world`、`lambda-settings-viewer`、`kintone-aruaru`、`hello-world-battle` を解ける。関数のコードは WebAssembly の中で解釈し、この機械のファイル、ネットワーク、プロセスには届かない。違いは「コマンドと起動」 | 所有者(2026-12-27) |
| チームごとの仮想マシン(`hello-world-battle`) | `a_registered_server_scores_every_minute_through_its_own_guest`、`a_probe_answers_only_for_its_own_server`、`a_disruption_runs_and_reverts_with_the_command_role_only`、`a_stack_is_complete_when_its_machine_runs_and_takes_it_along`、`a_request_comes_in_only_where_the_network_is_open`、`a_participant_gets_a_terminal_of_their_own_machine_only`、`a_machine_serves_takes_commands_and_survives_the_host` | 同等の代替。QEMU の仮想マシンをホスト自身が動かす。仮想マシンのネットワークはホストのプロセスの中で終わり、この機械、ほかのチーム、インターネットには届かない。端末は、Simulator の Console ではなく参加者画面で開く。ディスクは `tenkacloud simulator prepare` で一度だけ作る。違いは「コマンドと起動」 | 所有者(2026-12-27) |
| AWS の問題が API Gateway で公開する Web ページ | `a_team_opens_its_own_stacks_page_and_nothing_else_of_the_simulator`、`an_environment_is_ready_only_once_its_page_answers`、`aws_itself_needs_no_relay` | 維持。ローカルの Simulator では、そのチームのページだけを演習用のポートで中継する。実 AWS では、参加者が元の URL を直接開く | 所有者(2026-12-27) |
| 競技者アカウントの登録と一括登録 | `a_list_of_accounts_says_what_became_of_every_entry`、`an_account_stays_as_long_as_an_event_uses_it` | 維持 | 所有者(2026-12-27) |
| Google Cloud、Azure、さくらのクラウドの問題 | `a_flag_in_azure_is_scored_and_never_shown`、`another_process_goes_on_with_what_was_begun`、`a_deployment_whose_answer_got_lost_is_not_made_twice`、`what_another_connection_leads_to_is_never_removed`、`another_key_of_sakura_cloud_is_believed_only_for_what_it_finds`、`what_appears_only_after_its_creation_failed_is_removed_too`、`what_nobody_can_read_is_removed_all_the_same`、`teams_bring_their_own_clouds_only_where_the_operator_says_so` | 同等の代替。共有サービスを `--other-clouds` 付きで配置したときだけ使う。各社の API を再現した試験だけで確かめ、実際のクラウドは未検証 | 所有者(2026-12-27) |
| 複数のクラウドにまたがる問題と `composite-probe` の採点 | `one_problem_runs_in_four_clouds_at_once`、`a_target_waits_for_those_it_depends_on`、`a_stack_among_other_targets_is_given_only_what_it_takes` | 維持。同上 | 所有者(2026-12-27) |
| Google Cloud での組織間の分離 | `google_cloud_has_to_trust_this_organization_and_no_other` | 新規。1 つの運用者の AWS ユーザーを全組織が使うため、組織ごとに別の identity を発行する。運用者のどの identity も信頼しているサービスアカウントには配置しない。別の組織の identity を名指しで足した場合は見分けられない | 所有者(2026-12-27) |

### 問題デプロイ

| 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- |
| Docker 演習の作成、一時停止、再開、撤収 | `an_environment_is_retained_guarded_started_verified_and_removed`、`a_failed_start_removes_what_it_created` | 維持 | 所有者(2026-12-27) |
| チーム間のネットワーク分離 | `one_teams_start_waits_for_no_other_and_never_shares_its_addresses`、`a_failed_family_never_admits_and_keeps_the_installed_drops` | 維持 | 所有者(2026-12-27) |
| チームのコンテナが書いたファイルの分離 | `what_a_container_writes_belongs_to_its_team`、`an_environment_of_an_earlier_host_keeps_the_mounts_it_was_created_with` | 要承認。旧実装は、問題パックのフォルダを全チームで共有した。違いは「コマンドと起動」 | 所有者(2026-12-27) |
| 外部通信の承認 | `only_a_declared_request_of_the_pinned_problem_is_approved`、`approved_destinations_get_exact_tuples_and_nothing_else` | 維持 | 所有者(2026-12-27) |
| CloudFormation 演習 | `each_team_gets_its_own_stack_which_is_removed_again`、`a_stack_of_someone_else_is_neither_scored_nor_deleted` | 維持 | 所有者(2026-12-27) |
| ExternalId の必須化 | `the_external_id_is_one_private_file_and_every_role_requires_it`、`each_organization_deploys_with_an_external_id_of_its_own` | 維持 | 所有者(2026-12-27) |
| 自分のマシンのアプリを使う問題 | `an_application_folder_becomes_a_judged_problem_with_every_stack` | 維持。ローカルだけ。アプリは、実行ファイルに含まれる Simulator を `--aws-sdk-dir` 付きで起動する。別の Simulator は `--simulator-binary` で渡せる | 所有者(2026-12-27) |

### 採点と競技

| 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- |
| 同時提出と再送で二重に加点しない | `concurrent_submissions_award_a_flag_once_and_only_to_its_own_team`、`one_answer_scores_once_however_many_processes_take_it` | 維持 | 所有者(2026-12-27) |
| 減点、ヒント、複数フラグ | `penalties_hints_and_awards_add_up_and_a_solved_problem_is_settled`、`a_step_is_worth_what_it_declares_and_opens_only_its_own_explanation` | 維持 | 所有者(2026-12-27) |
| `attack-detection` による採点 | `a_stack_that_counts_attacks_earns_points_for_each_of_them` | 要承認。毎分、スタックの出力を読み直して増えた数に配点する。出力が SSM パラメーターの名前なら、その値を数とする。旧実装は展開時の値を使い続け、得点が入らなかった | 所有者(2026-12-27) |
| 定期採点 | `a_registered_server_scores_every_minute_through_its_own_guest`、`every_minute_is_scored_once_while_processes_take_turns` | 維持 | 所有者(2026-12-27) |
| Battle | `a_battle_keeps_every_move_and_every_tick_that_anybody_saw`、`a_changed_bundle_is_refused`、`looking_on_is_written_from_time_to_time_and_what_counts_at_once`、`a_match_of_another_version_goes_on_only_if_its_battle_can_read_it` | 維持。新しい大会では Rust 側のバンドラーを使う | 所有者(2026-12-27) |
| Battle の時計と終了 | `a_battle_knows_how_long_it_lasts_without_the_pauses`、`a_battle_ends_when_the_host_says_and_stays_as_it_ended` | 維持 | 所有者(2026-12-27) |
| `coordination/reset` による Battle のやり直し | `a_battle_starts_over_and_keeps_the_match_that_ended`、`a_battle_can_start_over_before_play_and_while_scoring_is_locked`、`a_battle_that_starts_over_is_the_same_new_match_for_every_process` | 維持。管理画面にも操作を加えた | 所有者(2026-12-27) |
| 部門ごとの順位と復旧の判定 | `every_division_has_a_ranking_of_its_own`、`an_outage_a_short_recovery_and_a_gap_are_no_recovery` | 維持 | 所有者(2026-12-27) |
| 途中で状態が変わった提出 | `an_environment_that_went_away_during_a_check_awards_nothing` | 維持 | 所有者(2026-12-27) |
| 提出式と自己申告の問題 | `an_answer_counts_once_and_a_report_is_marked_as_the_teams_own` | 維持 | 所有者(2026-12-27) |

### 学習と進行

| 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- |
| 前提問題のゲート、チーム別の例外、ボーナス | `a_locked_problem_opens_for_the_team_that_completed_its_gate_only`、`a_team_can_be_let_through_and_a_gate_can_pay_nothing` | 維持 | 所有者(2026-12-27) |
| 判定中に未解放になった問題 | `a_problem_that_was_locked_during_a_check_awards_and_reveals_nothing` | 維持 | 所有者(2026-12-27) |
| MCP | `an_agent_plays_for_its_own_team_and_leaves_no_secret_in_the_audit` | 維持 | 所有者(2026-12-27) |
| AI エージェントの部門とキー | `people_of_the_ai_division_watch_and_only_its_agent_operates_during_play` | 維持 | 所有者(2026-12-27) |

### レッドチームと障害演習

| 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- |
| 宣言済みの演習だけを対象に実行する | `a_disruption_may_only_run_commands_on_its_own_server`、`a_disruption_runs_and_reverts_with_the_command_role_only` | 維持 | 所有者(2026-12-27) |
| 得点の `effect`(障害による減点) | `a_disruption_can_take_points_off_every_minute_for_a_while` | 維持 | 所有者(2026-12-27) |
| `cfn-stack-update` | `a_stack_update_changes_what_it_names_and_takes_it_back`、`a_stack_update_that_got_lost_or_rolled_back_is_found_and_taken_back`、`a_stack_update_that_is_refused_or_changes_nothing_is_no_disruption` | 同等の代替。実 AWS だけで使う。変える先はチーム自身のスタックに限る。名前を挙げないパラメーターは今の値を保つ。旧実装はデフォルト値に戻していた | 所有者(2026-12-27) |
| `lambda-invoke` | `a_function_runs_once_and_is_asked_to_undo_what_it_did`、`a_function_that_failed_or_was_not_seen_ending_is_undone_at_once`、`a_function_that_may_run_long_or_refuses_is_not_a_disruption` | 同等の代替。実 AWS だけで使う。結果を確かめるため同期で呼び出し、タイムアウトが 10 秒以下の関数に限る。旧実装は送るだけだった | 所有者(2026-12-27) |

### 運用と連携

| 現行の契約 | 確認 | 区分 | 承認者 |
| --- | --- | --- | --- |
| 1 つのプロセスによる所有と再起動 | `state_is_private_and_has_one_writer`、`a_restart_keeps_teams_credentials_scores_receipts_and_runtimes` | 維持 | 所有者(2026-12-27) |
| 履歴の消去 | `a_confirmed_clear_removes_history_and_environments_and_keeps_organizer_access` | 維持 | 所有者(2026-12-27) |
| CTFd との連携 | `ctfd_scores_its_own_events_through_a_trusted_connection_only` | 維持。ローカルだけ | 所有者(2026-12-27) |
| Cloudflare 以外での共有サービス(`cloud serve`、`cloud key`、`cloud template`) | `a_platform_without_arguments_sets_variables`、`every_template_sets_variables_that_the_service_reads`、`a_role_takes_the_place_of_the_operators_user`、`nothing_leaves_this_machine_without_encryption`、`make tenkacloud-service-acceptance` | 新規。[アクセス設計](cloud-access.md)。旧 AWS 開催の代わりに AWS でも動かせる。実際のクラウドは未検証 | 所有者(2026-12-27) |
| 組織単位のバックアップ、復元、移動、削除 | `a_restored_organization_is_what_was_exported_for_whoever_knew_the_deleted_one`、`an_organization_moves_to_another_database_and_is_never_served_in_both` | 新規 | 所有者(2026-12-27) |
| 操作の履歴 | `nothing_secret_or_personal_is_stored` | 同等の代替。最新の 10,000 件を残す | 所有者(2026-12-27) |
| 主催者用の Terraform コマンド(実験段階) | `only_an_approved_plan_is_applied_and_only_once`、`what_changed_after_the_review_is_not_run`、`a_failure_keeps_the_state_and_an_apply_is_never_repeated` | 維持。保存した状態は旧実装と相互に読める | 所有者(2026-12-27) |

### 企業向けの認証(分冊 3)

| ID | 確認 | 残っていること | 承認者 |
| --- | --- | --- | --- |
| SEC-01 | `behind_access_nothing_is_served_without_it`、`keys_open_nothing_where_people_sign_in` | 実際の Cloudflare Access での 100 人の同時参加 | 所有者(2026-12-27) |
| SEC-02 | `two_companies_never_meet`、`another_host_sees_every_committed_row_and_no_other_organization` | なし | 所有者(2026-12-27) |
| SEC-03 | `one_person_is_shown_out_and_the_others_go_on`、`whoever_is_shown_out_gets_no_more_access_to_the_cloud` | 発行済みの AWS セッションは、期限まで使える | 所有者(2026-12-27) |
| SEC-04 | `a_service_for_companies_is_closed_until_a_provider_is_registered`、`the_published_examples_are_checked_as_their_authors_meant` | 実際の IdP での確認 | 所有者(2026-12-27) |
| SEC-05 | `an_outage_of_one_provider_stops_new_sign_ins_there_only`、`a_guesser_closes_the_door_for_newcomers_at_their_address_only` | なし | 所有者(2026-12-27) |
| SEC-06 | `nothing_secret_or_personal_is_stored` | なし | 所有者(2026-12-27) |

### 常設の暗号バトルと SaaS の開催(分冊 4)

| 受け入れ | 状態 | 確認 | 承認者 |
| --- | --- | --- | --- |
| （1） 開催日時なしで遊べる常設枠 | 実装済み。`cloud deploy --practice-seats` で開く。Cryptography Battle を 1 人で遊ぶ。遊べる時間は、枠の準備が終わった時から数える | `anybody_plays_alone_for_a_while_and_leaves_nothing_behind`、`deleted_rows_are_forgotten_once_they_are_many` | 所有者(2026-12-27) |
| （2） 主催者だけが大会を作る | 実装済み | `people_get_exactly_what_they_were_invited_to` | 所有者(2026-12-27) |
| （3） 開始前は提出とアクセスができない | 実装済み | `a_competition_runs_from_creation_to_teardown` | 所有者(2026-12-27) |
| （4） 100 名の同時入場で漏れない | 実装済み | `two_companies_never_meet`、負荷試験 | 所有者(2026-12-27) |
| （5） 一部が未準備なら始めない | 実装済み | `an_event_that_is_not_ready_at_its_start_waits_for_its_organizer` | 所有者(2026-12-27) |
| （6） 延期や再配信で二重に動かない | 実装済み | `an_event_is_deployed_started_ended_and_removed_at_its_times` | 所有者(2026-12-27) |
| （7） 終了、採点の確定、削除を区別する | 実装済み | `a_removal_that_was_refused_at_its_time_says_why_and_is_tried_again` | 所有者(2026-12-27) |
| （8） 未承認の実クラウドを起動しない | 実装済み(サービスの運営者が有効にしたクラウドだけを使う)。組織ごとの予算はない | `a_real_aws_stack_of_an_older_revision_is_never_touched` | 所有者(2026-12-27) |

### 非機能の受け入れ

| ID | 自動化した確認 | 残っていること | 承認者 |
| --- | --- | --- | --- |
| N-01 100 人の負荷 | 負荷試験(20 チーム、100 セッション、および 50 人 × 2 組織)を 30 分 × 3 回。ローカルのホストでも、100 セッションを 30 分 × 3 回。結果は「負荷と費用の記録」 | 実際の Workers と Turso での測定 | 所有者(2026-12-27) |
| N-02 正しさと可用性 | `one_answer_scores_once_however_many_processes_take_it`、`a_lost_answer_is_neither_repeated_nor_forgotten`、`every_minute_is_scored_once_while_processes_take_turns`、`concurrent_requests_of_several_hosts_lose_no_update` | なし | 所有者(2026-12-27) |
| N-03 応答時間 | 負荷試験の p95。3 回とも目標を満たした(「負荷と費用の記録」) | 実際のネットワークでの測定 | 所有者(2026-12-27) |
| N-04 過負荷 | `guessing_is_slowed_down_for_whoever_does_it`、`waiting_for_a_turn_is_not_the_endpoints_time` | 組織ごとの展開数の上限は、大会の環境数の上限だけ | 所有者(2026-12-27) |
| N-05 費用 | 負荷試験での CPU 時間、DB の行数、転送量と、公開された単価からの見積り(「負荷と費用の記録」) | 実際の請求額と、旧 AWS 開催での実測 | 所有者(2026-12-27) |
| N-06 運用 | `a_restart_keeps_teams_credentials_scores_receipts_and_runtimes`、`an_outage_of_one_provider_stops_new_sign_ins_there_only`、組織の書き出しと復元 | 運用担当者によるリハーサル | 所有者(2026-12-27) |
| N-07 安全な展開 | `cloud deploy` は配備中の版を使う大会の Battle を残す。「切替と切戻し」の試験 | プレビュー環境での確認と、担当者の承認 | 所有者(2026-12-27) |

## 負荷と費用の記録

### 共有サービスの測り方

2026-12-24 に、コミット `6834c2f` のコードで測りました。
実際の Cloudflare と Turso は使っていません。公開されている同じ実行環境を手元で動かしています。

```bash
make tenkacloud-workers-acceptance ARGS="--load 1800"
```

`cloud serve` は、2026-12-26 に 60 秒だけ測りました。100 人の 1 組織で、一覧の p95 は 63 ms、提出の p95 は 480 ms でした。
失敗した要求はなく、1 プロセスのメモリは最大 48 MB です。30 分の測定はしていません。以下は Workers の結果です。

| 項目 | 条件 |
| --- | --- |
| 場所 | 1 台の Linux コンテナ(Xeon 2.1 GHz、4 コア、メモリ 16 GB)。負荷をかける側も同じコンテナ |
| 実行環境 | `workerd` 2026-12-17 を 3 プロセス。すべてが 1 つの DB を共有する |
| DB | `sqld` 0.24.33。往復に 20 ms の遅延を加えた |
| 人数 | 1 チーム 5 人。1 人が 1 つのセッションを持つ |
| 画面の更新 | 1 人につき、進行状況を 5 秒ごと、自分の状況と得点の推移を 30 秒ごと、通知を 60 秒ごと |
| 提出 | Cryptography Battle の操作。全チームが同じ瞬間に送る |
| 重ねた処理 | 毎分の採点と、別の大会の予約した展開、開始、終了、撤収 |
| 回数 | 各 30 分を 3 回。3 回は同じコンテナで並行して実行した(負荷平均は平均 1.0、最大 2.7) |

### 共有サービスの応答時間と正しさ

時間は p50 / p95 / p99(ミリ秒)です。「一覧」は、4 種類の取得のうち p95 が最も長いもの(進行状況)です。

| 規模 | 回 | 要求数 | 一覧 | 提出の数 | 提出 |
| --- | --- | --- | --- | --- | --- |
| 100 人 1 組織 | 1 | 54,859 | 39 / 94 / 140 | 260 | 387 / 680 / 727 |
| 100 人 1 組織 | 2 | 54,837 | 38 / 88 / 135 | 240 | 336 / 644 / 917 |
| 100 人 1 組織 | 3 | 54,780 | 37 / 84 / 118 | 180 | 330 / 615 / 667 |
| 50 人 1 組織 | 1 | 27,430 | 35 / 70 / 84 | 130 | 175 / 282 / 375 |
| 50 人 1 組織 | 2 | 27,420 | 35 / 70 / 82 | 120 | 182 / 338 / 498 |
| 50 人 1 組織 | 3 | 27,410 | 35 / 72 / 86 | 110 | 172 / 370 / 389 |
| 50 人 × 2 組織 | 1 | 54,830 | 34 / 67 / 78 | 230 | 179 / 323 / 428 |
| 50 人 × 2 組織 | 2 | 54,810 | 34 / 67 / 77 | 210 | 181 / 327 / 357 |
| 50 人 × 2 組織 | 3 | 54,750 | 33 / 67 / 75 | 150 | 168 / 285 / 304 |

- 目標(一覧の p95 が 500 ms 以下、提出の p95 が 1 秒以下)を、すべての回で満たした。
- 提出の p99 は最長で 917 ms、最も遅い 1 件は 930 ms だった。
- 失敗した要求は 0 件だった。
- 受け付けた提出は、終了後の状態にすべて残っていた。
- 50 人の組織の応答時間は、隣に別の 50 人の組織があってもなくても、同じ範囲だった。提出の p95 は、1 組織だけのとき 282〜370 ms、2 組織のとき 285〜327 ms だった。

提出の時間の大半は、同じ Battle への同時の書き込みを順番に確定する待ち時間です。
書き込むプロセスが増えると長くなります。DB への往復を 28 ms とした模擬では、20 プロセスから
1 件ずつ同時に送ると p95 が 0.8 秒、40 プロセスでは 1.7 秒でした。拒否は 0 件です。
実際の Workers が何プロセスで動くかは選べないので、実環境での測定が必要です。

### 共有サービスが使った資源

1 時間の休止中は、大会のない組織だけがある状態です。

| 状態 | CPU 時間 | DB の読み取り | DB の書き込み | DB との転送 | 保存量 |
| --- | --- | --- | --- | --- | --- |
| 100 人 1 組織、30 分 | 358〜410 秒 | 42 万行 | 7,500〜7,900 行 | 389〜409 MB | 0.9 MB |
| 50 人 1 組織、30 分 | 153〜162 秒 | 25 万行 | 7,200〜7,300 行 | 216〜223 MB | 0.8〜0.9 MB |
| 50 人 × 2 組織、30 分 | 241〜258 秒 | 43 万行 | 10,500〜11,100 行 | 376〜386 MB | 1.2 MB |
| 休止中の 1 組織、1 時間 | 0.1 秒 | 180 行 | 0 行 | 0.1 MB | 0.1 MB 未満 |
| 休止中の 10 組織、1 時間 | 0.1 秒 | 180 行 | 0 行 | 0.1 MB | 0.1 MB 未満 |

CPU 時間は `workerd` 3 プロセスの合計です。ログは保存していません。
メモリは 1 プロセス最大 359 MB でした。手元の `workerd` は、上限がないためごみを回収せずに広がります。
同じ負荷の途中でごみを回収させると、1 つの Worker が使う量は、JavaScript が 5 MB 以下、Wasm が 8 MB 以下でした。
Workers の上限は 128 MB です。

### ローカルのホスト

2026-12-25 に、配布する形(C ライブラリを含む Linux x64)の実行ファイルで測りました。
同じコンテナ、同じ人数、同じ画面の更新と提出です。データはホストの SQLite に保存します。

```bash
make tenkacloud-acceptance ARGS="--load 1800"
```

| 回 | 要求数 | 一覧 | 提出の数 | 提出 | CPU 時間 | メモリ |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 54,760 | 20 / 310 / 390 | 160 | 501 / 571 / 579 | 793 秒 | 76 MB |
| 2 | 54,760 | 18 / 295 / 361 | 160 | 419 / 610 / 612 | 761 秒 | 76 MB |
| 3 | 54,799 | 20 / 317 / 390 | 200 | 438 / 591 / 597 | 802 秒 | 76 MB |

- 目標を、すべての回で満たした。失敗した要求は 0 件で、受け付けた提出はすべて残っていた。
- 100 人が同時に送った提出は、1 件ずつ順番に処理する。提出の時間の大半は、その待ち時間。
- 3 つのホストを並行して動かした(負荷平均は平均 1.4、最大 2.3)。1 つのホストが使った CPU は、平均でおよそ 0.4 コア。
- 毎分、別の大会を 1 つ、作成から撤収まで進めた。演習用のコンテナの負荷は含まない。

### 費用の見積り

次は公開された単価からの計算で、請求の実績ではありません。2026-12-24 に確認した単価を使い、無料枠と割引は引いていません。
旧 AWS 開催は東京リージョンの単価です。Lambda の実行時間は測っていないので、100 ms あたりで示します。

| 費目 | 共有サービス(Workers と Turso) | 旧 AWS 開催 |
| --- | --- | --- |
| 毎月の固定費 | Workers 5 ドル。Turso は 0 ドルから(有料プランは 4.99 ドルから) | DynamoDB の確保容量 9.75 ドル、シークレット 0.40 ドル、監視を有効にしたときのアラーム 4 本 0.40 ドル |
| 毎分の採点 | 休止中の CPU 時間に含む | Lambda 100 ms あたり月 0.06 ドル |
| 空の組織を 1 から 10 に増やしたとき | 固定費は変わらない | 1 組織に 1 式の配備が要るため、固定費が 10 倍になる |
| 100 人で 30 分(要求 5.5 万件) | 要求 0.017 ドル、CPU 0.008 ドル、DB の書き込み 0.008 ドル、合計およそ 0.03 ドル | API Gateway 0.23 ドル、Lambda の要求 0.01 ドル、実行時間は 100 ms あたり 0.07 ドル |

- 旧 AWS 開催で Turso を選ぶと、DynamoDB の費用はなくなる。
- どちらにも、演習用に展開したクラウド環境の費用と、画面の配信の費用は含まない。
- 共有サービスの配備と更新は `tenkacloud cloud deploy` 1 回で、組織の数だけ繰り返す作業はない。旧 AWS 開催は、組織ごとに `make deploy` が要る。

### 残っている確認

- 実際の Workers と Turso での応答時間、プロセス数、請求額。応答時間は、配置したサービスへ受け入れ試験を `--service` と `--load` 付きで実行すると測れる。
- 旧 AWS 開催への同じ負荷。Lambda の実行時間が分からないため、費用の差は見積りにとどまる。

## 利用者から見える違い

表の「維持」に含まれる、小さな違いです。どれも意図したものです。

### コマンドと起動

1. コマンドは `tenkacloud start`、`down`、`reset`、`clear`、`mcp`、`cloud`、`pack`、`simulator`、`terraform`、`vpn-seal`。
   チェックアウトでは `make local`、`make down`、`make local-reset`、`make local-clear` も使える。
2. `make local` には Rust(rustup)が要る。配布した実行ファイルには要らない。
3. カタログは実行ファイルに含まれる。起動のたびには取得しない。
   `--no-build` を付けると、前回ビルドしたカタログで始まる。
4. `HTTP_PROXY` などを設定していても起動する。
5. 端末が閉じたとき(SIGHUP)は、安全に停止する。端末への表示に失敗しても、ホストは続く。
6. AWS の Simulator は実行ファイルに含まれる。取得、更新の確認、版の固定(`--update-simulator`、`simulator-binaries`)はない。
   以前の Simulator が `simulator/practice.db` に残した環境は引き継がない。先に古い版で撤収する。
   `--simulator-binary` は、`--application` のアプリが起動する Simulator だけを替える。
   仮想マシンには、`--battle-bundle` の代わりに `tenkacloud simulator prepare` で作ったディスクと、機械に入っている QEMU を使う。
   `--simulator-endpoint` でつないだ別の Simulator では、仮想マシンを使う問題を選べない。
7. `runtime.compatibility` を満たさない問題は、起動時に拒否する。
8. 秘密のファイルを他人が読める場合は、エラーにする。`tenkacloud mcp --env-file` も同じ。
9. `make local`、`docker/host` のコンテナ、MCP は、すべて同じ実行ファイルを使う。
   npm の `start`、`bench:host`、`test:simulator-*`、`typecheck:host` などのスクリプトはなくなった。
10. Compose、`application.json`、`/verify` の応答などが不正なときの、エラーの文章が違う。
    Compose の独自タグは拒否する。
11. `/verify` の期限の 5 秒は、通信全体にかかる。
12. ホストが途中で停止した環境の片付けは、失敗ごとに 1 回だけ実行し、原因をまとめて記録する。
13. Linux の実行ファイルは、C ライブラリを中に含む。ディストリビューションの種類と版を選ばない。
    Debian 12、Ubuntu 22.04、Amazon Linux 2023、Alpine で起動を確かめた。
14. `tenkacloud --version` は、配布した版のタグと、問題パックが指定する版を表示する。
15. `tenkacloud pack validate --json` の `code` は、文書に載せていた公開のコード(`PACK_MANIFEST_INVALID` など)。
    旧実装は、文書にない内部のコードを出していた。ファイル名とその中の位置は、`file` と `path` に分ける。
16. `tenkacloud terraform` は、Terraform を時間で打ち切らない。旧実装は 5 分で強制終了した。
17. Compose の検査は、旧実装が通していた次の書き方も拒否する。どれも、主催者のコンピューターや他チームの環境に届く。
    - `~` や `$NAME` で始まるパスと、宣言していないボリューム
    - ボリュームとネットワークの `name`
    - URL からのビルド
    - 値を確定できない、または確認済みの一覧にない `security_opt`
    - `HOME` やプロキシなど、主催者の環境変数の参照
    - パス、公開するポート、ネットワークと環境変数の名前、`security_opt` で使う、`${NAME:-値}` 以外の形の変数
18. Compose には、Docker が使う変数と問題の秘密だけを渡す。問題の隣にある `.env` は読まない。
19. 問題のフォルダを書き込める形でコンテナに渡す Compose(`./state:/app/state` など)には、環境ごとの複製を渡す。
    旧実装は、全チームに問題パックの同じフォルダを渡していた。あるチームが書いた内容が他のチームに見え、大会が終わっても残った。
    ホストを root で動かすと、コンテナが書き込めず解けない問題もあった(`stackstack-recover`)。
    コンテナがホストと別の利用者で書いたファイルは、撤収のときに同じイメージのコンテナで消す
    (`what_a_container_wrote_as_another_user_goes_with_its_environment`)。
    旧実装や以前の版で作った環境は、作ったときのフォルダのまま動く。
20. ホストの終了時に、Docker 環境を 8 つまで同時に止める。旧実装は 1 つずつ止めた。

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
12. 障害の減点は、障害を実際に送った時点から数える。送信を拒否された障害では減点しない。
13. 障害の復旧を送れなかったとき、または送信が途中で止まったときは、送り直す。旧実装は、人の対応を待つ状態のまま止まった。
    復旧のコマンド自体が失敗したときは、これまでと同じく人の対応を待つ。
14. 起動条件を満たした障害に対象がないときは、その障害だけを失敗として履歴に残す。旧実装は、同じ大会の採点も止めた。
15. 応答の遅いアカウントは、他のチームの障害の開始を遅らせない。
16. `cfn-stack-update` でスタックの出力が変わっても、採点は配置したときの出力を使う。旧実装と同じ。問題は、変えても出力が変わらないパラメーターを選ぶ。
    型が `AWS::SSM::Parameter::Value<…>` のパラメーターは、名前を挙げなくても、更新のたびに CloudFormation が最新の値を読み直す。これも旧実装と同じ。
17. 問題のサーバーが種類(`Content-Type`)を付けずに返したテキストは、`text/plain` としてブラウザに表示する。
    旧実装では、ログなどのファイルがダウンロードになった。

### 画面の書き直し

主催者画面(`rust/crates/console`)と参加者画面(`rust/crates/portal`)は、Rust で書き直しました。共通の部品は `rust/crates/ui` にあります。
WebAssembly にして実行ファイルに含めます。URL、呼び出す API、画面の構成、日本語と英語の文言は、下に挙げた点を除いて同じです。

#### 両方の画面

1. 見た目は Cloudscape(AWS コンソールのデザインシステム)のまま。部品は Rust で書き直した。
    - Cloudscape の npm パッケージから、画面が使うクラスの CSS とアイコンだけを `scripts/cloudscape/extract.ts` で取り出す
    - サインインとチーム設定の画面は、旧画面の CSS をそのまま使う
    - イベントの詳細などで、旧画面では隙間なく並んでいた枠の間を 20px あける
    - 旧画面で途中まで表示していた長い大会名は、入るだけ表示する
2. WebAssembly を使えないブラウザでは動かない。
3. 実際の開催では使わないデモの機能は移していない。
    - `?demo=1`、`?goto=`、`/start`、ガイド付きのコース、仮のデータ
    - デモの問題だけにあった説明の動画と段階式の案内
4. JavaScript は、次の 3 つだけが残る。
    - WebAssembly を読み込む、自動生成のファイル
    - Battle の問題が持つ画面(`portal/*.tsx`)。問題の作者が React で書くもの
    - 任意で使う意味検索の、モデルを動かす部分(`rust/crates/console/js/meaning.js`)

公開サイトのデモは、React 版が残る TenkaCloud のコミットから作ります(サイトは別のリポジトリです)。

#### 参加者画面

1. ブラウザの端末は、xterm.js の代わりに Rust の `vt100` で表示する。
2. 結果カードの画像のファイル名は、アクセント記号を省かない。

#### 主催者画面

1. 問題の一覧と説明は、いつもホストから取得する。画面のファイルには含めない。
2. 選べない問題は、一覧に並べず、名前と理由を一覧の上に表示する。旧画面は「ローカル大会では未対応」などと表示し、選べない状態で並べた。
3. 日付と時刻は、1 つの欄で入力する。
4. 削除などの確認は、ブラウザの確認画面ではなく、画面の中のダイアログで行う。
5. 作成した直後の自動の配置が断られても、一度だけ表示する参加コードのダイアログは閉じない。
6. 意味検索は、結果を別の一覧にせず、問題の一覧を近い順の 5 件に絞る。絞り込みを変えたときは、まだ読んでいない問題だけを読む。
7. 意味検索のモデルを動かすファイルは、圧縮して配る。Cloudflare Workers が置ける静的ファイルは 1 つ 25 MiB までで、旧画面のファイル(約 27 MiB)は超えていた。
8. 組織を使わない開催の結果レポートには、主催者の行を出さない。
9. 競技者アカウントをまとめて登録するとき、重複と件数は、送った後にサーバーが 1 行ずつ判定する。

次の表示と操作は、使う場面がないか、別の場所で同じことができるため、移していません。

| 移していないもの | 理由 |
| --- | --- |
| 主催者のアカウントで試す確認、容量の警告、AWS アカウントの列、展開の強制やり直し | 旧 AWS 開催だけが使う |
| 問題ごとのリージョンの選択 | ローカル開催の画面には元からない。共有サービスは 1 つのリージョンに展開する |
| 登録後に開く Simulator の接続の案内 | ローカルのホストが自動で接続する |
| 競技者アカウントの提供者を選ぶ欄 | 登録できるのは AWS だけ。ほかのクラウドは接続の画面で登録する |
| 閲覧者が見る招待の一覧 | 招待を扱えるのは管理者だけ |
| 参加者とチームの表の折りたたみ、参加者の人数の集計欄 | 表がそのまま同じ内容を示す |

### 共有サービスだけの扱い

1. 開始時刻に全チームの環境が準備できていないと、始めない。「開始保留」を表示し、主催者の操作を待つ。
2. 予約撤収は、開催中の大会を終えてから進む。拒否された操作と、途中で失敗した撤収は、理由を表示して毎分やり直す。
   `deployFiredAt` と `teardownFiredAt` は返さない。`deployAt` と `teardownAt` は `null` で取り消せる。
3. 参加者の AWS の権限は、セッションポリシーで絞る。CLI の期限は、鍵の期限と大会の終了の早い方。
4. 実 AWS では、`/portal/me` の `deployLog` は空。ログは `portal/me/deploy-logs` で取得する。
5. AWS の問題は、サービスごとに 1 つのリージョンへ展開する。
6. 確定できたか分からない書き込みは、503 `outcome_unknown` を返す。成功とは表示しない。
7. Battle の状態が大きすぎるときは、507 `state_over_budget` を返す。
8. 認証の試行は、1 つのアドレスにつき 1 分 10 回まで。正しい鍵を持つ人は締め出さない。`cloud serve` はプロセスごとに数える。
9. 組織を閉じると 503 `organization_closed` を返す。削除した組織の名前は、復元以外では使えない。
10. チームの参加コードとエージェントの鍵は、暗号化して保存する。
11. IdP を使う組織では、人が使う MCP クライアントはサインインできない。AI エージェントの鍵は使える。
12. 参加者への招待は、招待されたチームへの直接の参加になる。
13. 操作の履歴に、Battle の操作は含まない。
14. `cloud deploy` は、いまより弱い保護への変更を拒否する。変えるときは `--drop-protection` を付ける。
    AWS の環境が残っている間は、`--aws-account` を別のアカウントに変えることも拒否する。
15. カタログは、すべての組織で 1 つ。
16. `practice` という名前の組織は、「今すぐ遊ぶ」だけが使う。主催者はいない。
17. IdP を別の発行者に変えると、前の IdP で入った人は全員サインアウトになる。新しい招待で入り直す。

### AWS 以外のクラウド

旧実装の動きを、そのままでは移していない点です。

1. 開催できるのは共有サービスだけ。ローカルのホストは、接続の登録を 422 で拒否し、問題も選べない。
2. 旧画面で選べたのは、さくらのクラウドの問題だけだった。Google Cloud、Azure、複数のクラウドの問題も選べるようにした。
3. Google Cloud は、AWS ユーザーの名前ではなく、組織ごとの identity を信頼する。旧 AWS 開催の設定は、そのままでは使えない。
4. 接続を使う環境が残っている間は、接続を削除できない。別の場所を指す接続に変えたときは、元の接続を登録し直すまで撤収しない。さくらのクラウドのキーからは、どのアカウントのものかが分からない。別のキーに変えたあとで環境が見つからなければ、消えたとみなさず、撤収の失敗として示す。
5. 同じ名前の配置が別の環境のものだったときは、使わず、消さない。さくらのクラウドには持ち主の印を付けられないため、環境ごとに違う名前だけで見分ける。
6. 提供者が秘密と示した出力は、問題が宣言していなければ保存しない。解答になる出力は表示しない。
7. Azure の Bicep は、`cloud deploy` を実行する端末の `bicep` コマンドで ARM テンプレートに変換して固定する。コマンドがなければ、その問題を理由付きで外す。
8. 旧実装の誤りを直した。Google Cloud と Azure の撤収は、作った資源も消す。さくらのクラウドの `application.json` は、イメージの名前ではなくアプリの定義として読む。
9. 配置と撤収は、提供者が終わらせなければ失敗として示す。撤収は、受け付けてから最長 2 時間で打ち切る。主催者はやり直せる。
   提供者が配置の問い合わせに応答しない状態が 3 分続いたときは、失敗とする。権限不足などで拒否されたときは、待たずに失敗とする。
10. Terraform のモジュールは、チーム自身のバケットに、内容のハッシュを名前にして置く。同じ名前のものがすでにあれば、中身を読み直さずに使う。旧実装と同じ。
11. 複数のクラウドの環境は、依存の順序に関係なく、同時に撤収する。旧実装と同じ。
12. 参加者用の画面に、複数のクラウドの問題の AWS コンソールを開くボタンはない。旧画面にもなく、API だけがある。出力は「対象: 名前」の形で表示する。

`hello-multicloud` のさくらのクラウドの定義は、イメージの名前が約 136 文字ある。AppRun の API 仕様の上限は 128 文字なので、実際の API は拒否する可能性がある。問題は [TenkaCloudChallenge](https://github.com/susumutomita/TenkaCloudChallenge) にある。

## 移していない機能

### 旧 AWS 開催の API

旧 AWS 開催にあった次の API は、Rust の API にありません。使う画面も、共有サービスでは表示しません。

| 機能 | 理由 | 代わりの方法 |
| --- | --- | --- |
| `/deployments` の一覧、再試行、スタックの進捗 | 大会の詳細が同じ内容を返す | `/events/:id` とその操作 |
| `/problems/:id/deploy` と `/problems/:id/deployments` | 大会に属さない展開をしない | 1 チームの大会を作る |
| `/portal/me/cast-event`、`/portal/me/event-inbox` | 使う画面がない | なし |
| `/admin/capacity` | DynamoDB の容量の設定。Turso にはない | なし |
| `/admin/users`、`/admin/tenant-saml-config` | Cognito の利用者と SAML の設定 | 組織のメンバーと OIDC |
| `.well-known/oauth-protected-resource/mcp` | Cognito による MCP の認可 | チームの鍵 |

### 開発用のコマンド

| 機能 | 理由 | 代わりの方法 |
| --- | --- | --- |
| `bun run pack` の `install`、`list`、`inspect`、`remove`、`activate`、`deactivate` | 保存先は旧 AWS 開催の配布物に入るだけで、大会の問題一覧には出ない | `tenkacloud start --catalog <directory>` か `catalog-sources.json` |
| `tenkacloud-pack-report` | 公開していないパッケージのコマンドで、`pack validate` と同じ検証をしていた | `tenkacloud pack validate --json`。パックの ID、版、ファイルの指紋も出る |
| `tenkacloud-pack-test` | 同上 | `tenkacloud pack test`。試験の書き方は同じ。採点の違いは下記 |
| `bun run onboarding:verify-custom-challenge` | 確認する条件を変えずに Rust へ移した | `tenkacloud pack verify-tutorial`。例の問題は `tenkacloud pack example` が作る |
| `scripts/deploy-battles.sh`、`destroy-battles.sh`(`make deploy-battles`、`make destroy-battles`) | 大会を作らずに問題のテンプレートを試す処理を Rust へ移した。違いは下記 | `tenkacloud pack deploy`、`tenkacloud pack destroy`。`make` の名前は同じ |
| `bun run tenkacloud turso-live` | 旧 AWS 開催が使う Turso の設定 | `tenkacloud cloud deploy` |

`tenkacloud pack test` の採点は、次の 2 つの場合だけ変更前と違います。

| 場合 | 変更前 | `tenkacloud pack test` |
| --- | --- | --- |
| `phased-polling` の採点 | URL のパス `metaPath` を出力の名前とみなし、その出力があれば成功 | 有効かどうかだけを確かめる。得点は参加者の操作で決まるため |
| 確かめる URL の出力が空 | 失敗(`failure`) | 採点できない(`not-runnable`) |

`phased-polling` の試験に `expected.score` があると通らなくなります。その行を消してください。

`tenkacloud pack deploy` と `destroy` は、スタックの名前、渡す値の種類、失敗したスタックの作り直し、続きの問題を止めないことを変えていません。
次の点が違います。

| 点 | 変更前 | `tenkacloud pack deploy` と `destroy` |
| --- | --- | --- |
| 認証情報 | AWS CLI の設定。プロファイルも使える | `AWS_ACCESS_KEY_ID` などの環境変数だけ。プロファイルは `aws configure export-credentials --format env` で書き出す |
| 更新時の `ExternalId` と `__RANDOM_PASSWORD__` | 実行のたびに変わる | 前の値を使い続ける |
| 同じ名前の、試し配置ではないスタック | 名前だけで更新、削除する | タグを確かめ、触れない。旧 AWS 開催の大会のスタックは同じ名前になるので、これも除く |
| テンプレートが宣言していない値 | 黙って除く | 渡す。大会で断られるテンプレートは、ここでも断られる |
| 配置の失敗 | 状態だけ | 失敗したリソースと理由も表示する |
| タグ | `DeployedBy` は `deploy-battles.sh`。`TenantId`、`JobId`、`BatchId` は `unknown` | `DeployedBy` は `tenkacloud pack deploy`。残りの 3 つは付けない |
| `ExternalId` と運営アカウントの指定 | 環境変数 `PROBLEM_EXTERNAL_ID`、`TENKACLOUD_ACCOUNT_ID` | `--external-id`。運営アカウントは、いつも認証情報のアカウント |
| 別アカウントのロール(`COMPETITOR_ROLE_ARN`)、非公開問題の zip(`CHALLENGE_PAYLOAD_URL`) | 旧 AWS 開催の CodeBuild が使う | なし |

`bun run pack` と `turso-live` の 2 つと、CodeBuild のための `scripts/deploy-battles.sh`、`delete-battles.sh` は、旧 AWS 開催と一緒に削除しました。

カタログの取得、画面のビルド、実行ファイルの梱包も Rust に移しました(`rust/crates/build/`)。
`packages/`、`scripts/host-build/`、`scripts/problem-pack/` は削除しました。
次は、実行ファイルと Workers に入らないので TypeScript のまま残します。

- Cloudscape のスタイルとアイコンの取り出し、依存関係の監査、リポジトリの検査
- 問題の作者が使う型(`rust/crates/battle/sdk/`、`rust/crates/portal/js/`)

演習 Keep It Cold は、Web サイトの一部なので [TenkaCloudSite](https://github.com/susumutomita/TenkaCloudSite) へ移しました。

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

例外が 1 つあります。得点だけを減らす障害は、変更前の版にない機能です。
大会で使った後は、変更前の版がそのデータを読めません。手順 2 のコピーに戻してください。

### 旧 AWS 開催の削除

2026-12-26 に、リポジトリの所有者の指示で取り込みました([PR #3702](https://github.com/susumutomita/TenkaCloud/pull/3702))。
次の 2 つは、取り込む前に済ませる予定でしたが、済んだという記録がありません。

1. 実際の Cloudflare、Turso、AWS で、旧方式と同じ大会を開き、得点と権限を比べる。
   配置したサービスに対して、[受け入れ試験を `--service` 付きで実行](../../rust/README.md#on-a-deployed-service)する。
   Google Cloud、Azure、さくらのクラウドを使っている場合は、それぞれでも比べる。
2. 旧方式で配備した環境が残っていれば、配置したときの版の `make destroy` で撤収する。
   手順は[配置ガイド](../../DEPLOYMENT_GUIDE.md#previous-aws-hosting)にある。

削除したのは、`infrastructure/` の Lambda と CDK、`make deploy` などのコマンド、問題パックの保存先です。
主催者画面からは、Cognito と SAML でのサインイン、利用者、設定、容量、展開一覧のページも消えました。
競技者アカウントの初期設定に使う `infrastructure/templates/competitor-bootstrap.yaml` は残しています。
公開済みの画面がこの場所の URL を案内しているため、移動もしません。

旧方式が必要になったら、削除の変更を revert します。配置済みの環境は、この削除の影響を受けません。
