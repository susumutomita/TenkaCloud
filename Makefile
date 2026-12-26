.DEFAULT_GOAL := help
HELP_LANG ?= en
HELP_SCOPE ?= user
HELP_RENDERER := scripts/ops/make-help.awk
# Where rustup puts Rust. The terminal in which it was installed does not look there yet.
export PATH := $(PATH):$(or $(CARGO_HOME),$(HOME)/.cargo)/bin

# ===== Help | ヘルプ =====
.PHONY: help

help: ## Show command help (HELP_LANG=ja for Japanese) | コマンド一覧を表示 (HELP_LANG=ja で日本語)
	@awk -v lang="$(HELP_LANG)" -v scope="$(HELP_SCOPE)" -f $(HELP_RENDERER) Makefile

# ===== Setup / Build | セットアップ / ビルド =====
.PHONY: install install_ci build typecheck

install: ## Install development dependencies safely | 開発依存関係を安全設定でインストール
	# --ignore-scripts: defuse mini-shai-hulud 2nd wave (Flatt Tech, 2026-05-12).
	# bun does not honour npm_config_ignore_scripts or .npmrc's ignore-scripts,
	# so the flag is required on every invocation. Husky's `prepare` is skipped
	# along with everything else, so we re-bootstrap it explicitly afterwards.
	bun install --ignore-scripts
	bun x husky
install_ci: ## Install locked CI dependencies without lifecycle scripts | lockfile固定・script無効でCI依存関係をインストール
	bun install --frozen-lockfile --ignore-scripts
CATALOG_SOURCES ?= catalog-sources.json
.PHONY: catalog-download catalog-prepare
catalog-download: ## Download selected catalog repositories without executing them | 選択した問題repoをコード実行なしで取得
	bun run catalog download $(CATALOG_SOURCES)
catalog-prepare: ## Prepare the selected catalog for builds | 選択した問題catalogのbuild用ビューを作成
	bun run catalog prepare
# How many workspaces `typecheck` runs at once. 1 (serial, fail-fast, output in order)
# is the default a developer wants in a terminal; CI passes WORKSPACE_JOBS=4 because one
# `tsc --noEmit` uses a single core and the serial chain left three of the runner's four idle.
WORKSPACE_JOBS ?= 1

build: catalog-prepare ## Build the interfaces that the executable carries | 実行ファイルに入れる画面をbuild
	bun run build:host
typecheck: ## Type-check every TypeScript workspace (WORKSPACE_JOBS=n for parallel) | 全workspaceのTypeScript型検査
	bun run typecheck:scripts
	bun run scripts/workspace/run-workspaces.ts typecheck --jobs $(WORKSPACE_JOBS)

# ===== Test | テスト =====
.PHONY: test test-changed test-coverage test-scripts

test: ## Run tests in every workspace | 全workspaceのテストを実行
	bun run test
test-changed: ## Run only the tests affected by uncommitted changes | 未commitの変更に関係するテストだけを実行
	bun run test:changed
test-coverage: ## Run the tests of every workspace with coverage | 全workspaceのテストをcoverage付きで実行
	bun run test:coverage
# Fast script checks only; `make test` runs every suite.
test-scripts: ## Run fast script and generated-file checks | scriptと生成物を高速検証
	bun run test:scripts

# ===== Quality gates | 品質ゲート =====
.PHONY: audit-deps dup-check dup-baseline dead-code \
        before-commit ci-local

# 依存 package の lifecycle script 監査 (mini Shai-Hulud 2nd 対策)。
audit-deps: ## Audit dependency lifecycle-script changes | 依存packageのlifecycle script差分を監査
	bun run audit:dependencies

# jscpd ベースライン・ラチェット。 重複ゼロは強制しない (責務分離の意図的重複は baseline に焼き込み
# 済み)。 baseline を超える新しいコピペ / 再実装だけ fail させる。
dup-check: ## Fail when code duplication grows past the baseline | 重複がbaselineを超えたらfail
	bun run scripts/quality/check-duplication.ts
dup-baseline: ## Re-freeze the duplication baseline (justify increases in the PR) | 重複baselineを現状で更新
	bun run scripts/quality/check-duplication.ts --update

# knip デッドコードスキャン (#2866 でゲート化)。 検出の典型的な false positive は「新しい entrypoint
# が knip.json の workspace entry glob に無い」ケースで、 正しい修正は entry glob の追加 (gate の無効
# 化ではない)。 既知の盲点: root workspace は scripts/** を entry 扱いにしているため scripts/ 内の
# 未使用 export は検出対象外 (未使用 file は検出される)。
dead-code: ## Fail on unused files/exports found by knip | knipで未使用コード検出(ゲート)
	bun run dead-code

# Pre-PR gate for the product BODY, run by the pre-commit hook. Tests cover only the changed
# files (#3367); the required CI check `ci` runs every test.
GATE_CHECKS := lint dead-code test-changed

before-commit: $(GATE_CHECKS) ## Run lint, dead-code and the tests for changed files | commit前のlint・dead-code・変更範囲のテストを実行

# `before-commit` は lint・dead-code と、変更したファイルに関係するテストを実行する。全テストは
# `make test`、CI 全体の再現には ci-local を使う。
# (CI は audit-deps / catalog validation / build も走らせる)。`ci-local` は CI が走らせるものを
# CI と同じ順で全部走らせる (Codecov upload だけ除く)。
ci-local: ## Run the full GitHub Actions gate locally | GitHub Actions相当の全gateをローカル実行
	git fetch --no-tags origin main:refs/remotes/origin/main
	$(MAKE) audit-deps
	$(MAKE) dead-code
	$(MAKE) validate-problems
	$(MAKE) lint-text
	$(MAKE) lint-format
	$(MAKE) lint-ts
	bun run test:root
	bun run test:rust
	$(MAKE) typecheck
	$(MAKE) test-coverage
	$(MAKE) build

# ===== Lint / Fix | Lint / 修正 =====
.PHONY: lint lint-md lint-text lint-format lint-eslint-scope lint-ts lint-ts-prune \
        fix fix-md fix-text fix-format

lint: lint-md lint-text lint-format lint-eslint-scope lint-ts ## Check Markdown, prose, code formatting, and typed TS lint | Markdown・文章・code format・型付きTS lintを検査
fix: fix-md fix-text fix-format ## Fix all automatically repairable lint issues | lint可能な問題を一括修正

lint-md: ## Check Markdown conventions | Markdown規約を検査
	bun run lint:md
lint-text: ## Check Japanese and technical-writing conventions | 日本語・技術文章規約を検査
	bun run lint:text
lint-format: ## Check code formatting with Biome | Biomeでcode formatを検査
	bun run lint:format
# #3014: 対象は repo 全体 (`eslint .`)。 型情報を要する rule は `scripts/**` だけに効く
# (eslint.config.mjs の typedSourceFiles) が、 strict / stylistic / sonarjs は全 workspace に効く。
# 既存違反は `eslint-suppressions.json` に file × rule の件数として焼いてあり、 その件数以下なら緑、
# 1 件でも超えたら赤。
#
# 違反を直して件数が ceiling を下回ると ESLint は "There are suppressions left that do not occur
# anymore" で exit 2 になる。 これは失敗ではなく「ceiling を下げろ」という催促で、 `make
# lint-ts-prune` を実行して差分を commit するのが正しい応答 (= ratchet が下がる唯一の経路)。
# ceiling を手で編集しないこと。
#
# 並行 agent 運用では複数の branch が同時に prune して `eslint-suppressions.json` が衝突する。
# 解決はどちらかを選ぶのではなく、 merge 後の tree で `make lint-ts-prune` を流し直すこと。
# 片側を採用すると、 もう片側で直したはずの違反が ceiling に残り regression を素通しする。
lint-ts: ## Check the whole repo with ESLint against the frozen ceiling | repo全体をESLintで検査(既存違反はceilingで凍結)
	bun run lint:ts
# ESLint の ignores が .gitignore から drift していないか検査する。 drift すると生成物や nested
# worktree まで lint 対象になり、 ceiling が machine 依存になる (#3014 で実際に踏んだ)。
lint-eslint-scope: ## Fail when ESLint would lint git-ignored paths | ESLintがgit-ignored pathを対象にしていたら落とす
	bun run lint:eslint-scope
lint-ts-prune: ## Lower the ESLint ceiling to today's violation count | ESLintのceilingを現在の違反件数まで下げる
	bun run lint:ts:prune
fix-md: ## Automatically fix Markdown violations | Markdown規約違反を自動修正
	bun run fix:md
fix-text: ## Automatically fix prose violations | 文章規約違反を自動修正
	bun run fix:text
fix-format: ## Automatically format code with Biome | Biomeでcode formatを自動修正
	bun run fix:format

# ===== Problem catalog validation | 問題カタログ検証 =====
.PHONY: validate-problems

# Acquisition uses the platform-owned schema and validates bilingual README files without executing pack scripts.
validate-problems: ## Verify selected immutable catalog snapshots | 選択した問題snapshotの固定版とdigestを検証
	bun run catalog validate

# ===== Problem Packs (author-side CLI) | 問題パック（作成者向けCLI） =====
.PHONY: pack-init pack-validate pack-test pack-example pack-verify-tutorial
LOCAL_EXECUTABLE := rust/target/local/tenkacloud

pack-init: $(LOCAL_EXECUTABLE) ## Create a problem pack to begin with | 問題packの雛形を作成
	@$(LOCAL_EXECUTABLE) pack init $(ARGS)
pack-validate: $(LOCAL_EXECUTABLE) ## Validate a problem pack manifest and assets | 問題packのmanifestとassetを検証
	@$(LOCAL_EXECUTABLE) pack validate $(ARGS)
pack-test: $(LOCAL_EXECUTABLE) ## Run the scoring tests of a problem pack offline | 問題packの採点試験をofflineで実行
	@$(LOCAL_EXECUTABLE) pack test $(ARGS)
pack-example: $(LOCAL_EXECUTABLE) ## Create a problem scored by a flag to begin with | flagで採点する例の問題を作成
	@$(LOCAL_EXECUTABLE) pack example $(ARGS)
pack-verify-tutorial: $(LOCAL_EXECUTABLE) ## Check the pack of the last tutorial lesson | チュートリアル最後の問題packを確認
	@$(LOCAL_EXECUTABLE) pack verify-tutorial $(ARGS)

# ===== Host candidate | host candidate =====
# Within rust/, because that is where rustup finds the pinned toolchain.
.PHONY: tenkacloud tenkacloud-package tenkacloud-acceptance tenkacloud-workers-acceptance tenkacloud-service-acceptance
# On Linux the C library is linked in. Otherwise the executable would only start where that library
# is at least as new as on the machine that built it.
ifeq ($(shell uname -s),Linux)
STATIC_TARGET := $(shell uname -m)-unknown-linux-musl
endif
tenkacloud: rust-installed ## Build the single-executable host with its interfaces and catalog | 画面と問題カタログを含む単一実行ファイルをビルド
	@[ -z "$(STATIC_TARGET)" ] || command -v musl-gcc > /dev/null || { echo "The executable is linked statically with musl-gcc. Install it first, on Debian and Ubuntu with: sudo apt install musl-tools" >&2; exit 1; }
	$(if $(STATIC_TARGET),cd rust && rustup target add $(STATIC_TARGET))
	bun run build:host
	cd rust && cargo run --locked --package tenkacloud-wasm-bundle -- service ../.tenkacloud/worker
	cd rust && TENKACLOUD_ASSETS="$(CURDIR)/.tenkacloud" TENKACLOUD_WORKER="$(CURDIR)/.tenkacloud/worker" cargo build --release --locked --package tenkacloud $(if $(STATIC_TARGET),--target $(STATIC_TARGET))
	$(if $(STATIC_TARGET),install -D rust/target/$(STATIC_TARGET)/release/tenkacloud rust/target/release/tenkacloud)
tenkacloud-package: ## Pack that executable with its licenses and a checksum (OUTPUT=.cache/release) | 単一実行ファイルをライセンス表記とchecksum付きで梱包
	bun run release:executable rust/target/release/tenkacloud $(or $(OUTPUT),.cache/release)
tenkacloud-acceptance: ## Hold a test competition on that executable (ARGS="--simulator --docker" for more) | 単一実行ファイルで試験大会を開く
	cd rust && cargo run --locked --package tenkacloud --example acceptance -- target/release/tenkacloud $(ARGS)
WORKERS_RUNTIME := $(CURDIR)/.cache/workers-runtime
tenkacloud-workers-acceptance: ## Hold it on the Workers that the executable writes (Linux x64, uses Docker) | 単一実行ファイルが書き出すWorkersで試験大会を開く
	scripts/quality/workers-runtime.sh $(WORKERS_RUNTIME)
	cd rust && TENKACLOUD_SQLD=$(WORKERS_RUNTIME)/sqld cargo test --locked --package tenkacloud-replica --test turso -- --include-ignored
	$(MAKE) tenkacloud-acceptance ARGS="--workerd $(WORKERS_RUNTIME)/workerd --sqld $(WORKERS_RUNTIME)/sqld $(ARGS)"
tenkacloud-service-acceptance: ## Hold it on the executable as the shared service of a container (Linux x64, uses Docker) | 単一実行ファイルを共有サービスとして起動して試験大会を開く
	scripts/quality/workers-runtime.sh $(WORKERS_RUNTIME)
	$(MAKE) tenkacloud-acceptance ARGS="--sqld $(WORKERS_RUNTIME)/sqld $(ARGS)"

.PHONY: local down local-reset local-clear release-check release-candidate
# The same host as in a released executable, with the interfaces and the problems of this checkout,
# and with its state in .tenkacloud. LOCAL_ARGS=--no-build starts what was built last.
LOCAL_HOST := TENKACLOUD_HOME="$(CURDIR)/.tenkacloud" $(LOCAL_EXECUTABLE)
$(LOCAL_EXECUTABLE):
	@echo "The executable is not built yet. Run make local-build first." >&2; exit 1
.PHONY: local-build rust-installed
rust-installed:
	@command -v cargo > /dev/null || { echo "TenkaCloud is built with Rust. Install it as https://rustup.rs says, then run this again." >&2; exit 1; }
local-build: rust-installed
	@bun run catalog download "$(CATALOG_SOURCES)"
	@bun run build:host --summary
	@cd rust && TENKACLOUD_ASSETS="$(CURDIR)/.tenkacloud" cargo build --profile local --locked --package tenkacloud
local: $(if $(filter --no-build,$(LOCAL_ARGS)),$(LOCAL_EXECUTABLE),local-build) ## Start the unified local competition console | ローカル競技コンソールを起動
	@$(LOCAL_HOST) start $(filter-out --no-build,$(LOCAL_ARGS))
down: $(LOCAL_EXECUTABLE) ## Stop owned local runtimes and preserve event data | 所有するローカル環境を停止し大会データを保持
	@$(LOCAL_HOST) down $(LOCAL_ARGS)
local-reset: $(LOCAL_EXECUTABLE) ## Rotate the organizer key; preserve event and participant data | 主催者キーを再発行し大会・参加者データを保持
	@$(LOCAL_HOST) reset $(LOCAL_ARGS)
local-clear: $(LOCAL_EXECUTABLE) ## Confirm and clear local event history and owned Docker data | 確認してローカル大会履歴と所有Dockerデータを消去
	@$(LOCAL_HOST) clear $(LOCAL_ARGS)

release-check: ## Validate the unpublished host candidate contract | 未公開 host candidate の契約を検証
	bun run release:check
release-candidate: ## Record an already built image digest and source pins | build 済み image digest と source pin を記録
	bun run release:candidate $(ARGS)

# ===== Problem deploy smoke test | 問題デプロイのスモークテスト =====
.PHONY: deploy-battles destroy-battles

# 引数に問題フォルダを取り、順次 CFn deploy する開発者向け smoke test ツール。大会を作らずに、
# CFn template と AWS 権限の正しさだけを確認する。`BATTLES` は必須 (= default を持たない):
# 引数なしで叩いたときに silently deploy が始まる事故を防ぐため。認証情報は AWS_ACCESS_KEY_ID など、
# region は AWS_REGION から取る。
#   make deploy-battles BATTLES="problems/battles/security-battle-royale" TEAM_SLUG=alpha
TEAM_SLUG ?= demo-team

deploy-battles: $(LOCAL_EXECUTABLE) ## Smoke-deploy selected problem templates to AWS | 指定した問題templateをAWSへsmoke deploy
	@$(LOCAL_EXECUTABLE) pack deploy $(BATTLES) --team="$(TEAM_SLUG)" $(ARGS)
destroy-battles: $(LOCAL_EXECUTABLE) ## Delete smoke-deployed problem stacks (WAIT_FOR_DELETE=true waits) | smoke deployした問題stackを削除
	@$(LOCAL_EXECUTABLE) pack destroy $(BATTLES) --team="$(TEAM_SLUG)" $(if $(filter true,$(WAIT_FOR_DELETE)),--wait) $(ARGS)
