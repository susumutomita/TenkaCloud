.DEFAULT_GOAL := help
HELP_LANG ?= en
HELP_SCOPE ?= user
HELP_RENDERER := scripts/make-help.awk
# Where rustup puts Rust. The terminal in which it was installed does not look there yet.
export PATH := $(PATH):$(or $(CARGO_HOME),$(HOME)/.cargo)/bin

# ===== Help | ヘルプ =====
.PHONY: help

help: ## Show command help (HELP_LANG=ja for Japanese) | コマンド一覧を表示 (HELP_LANG=ja で日本語)
	@awk -v lang="$(HELP_LANG)" -v scope="$(HELP_SCOPE)" -f $(HELP_RENDERER) Makefile

# ===== Setup / Build | セットアップ / ビルド =====
.PHONY: install build
# Builds what the executable carries. Within rust/, because that is where rustup finds the pinned
# toolchain.
BUILD := cd rust && cargo run --locked --package tenkacloud-build --

install: ## Check every commit in this checkout before it is made | このcheckoutでcommit前の検査を有効にする
	git config core.hooksPath .githooks
CATALOG_SOURCES ?= catalog-sources.json
.PHONY: catalog-download catalog-prepare
catalog-download: ## Download selected catalog repositories without executing them | 選択した問題repoをコード実行なしで取得
	$(BUILD) catalog download "$(CATALOG_SOURCES)"
catalog-prepare: ## Prepare the selected catalog for builds | 選択した問題catalogのbuild用ビューを作成
	$(BUILD) catalog prepare
build: ## Build the interfaces that the executable carries | 実行ファイルに入れる画面をbuild
	$(BUILD) interfaces

# ===== Test | テスト =====
.PHONY: test test-changed

test: ## Check the format and the rules of the Rust workspace, then run every test | Rustの書式と規則を検査し、すべてのテストを実行
	cd rust && cargo fmt --all --check && cargo clippy --workspace --all-targets --locked && cargo test --workspace --locked
# What the tests also read outside of rust/.
TESTED := rust/% docs/site/reference.json .claude/skills/tenkacloud-setup/% .github/workflows/% .vscode/% Makefile
CHANGED = $(shell git diff --name-only --no-renames HEAD; git ls-files --others --exclude-standard)
test-changed: ## Run every test if an uncommitted change can affect one | 未commitの変更がテストに関わるときだけ全テストを実行
	$(if $(filter $(TESTED),$(CHANGED)),$(MAKE) test)

# ===== Quality gates | 品質ゲート =====
.PHONY: before-commit ci-local

# The Git hook runs this before each commit. The required check `ci` runs every test in any case.
before-commit: lint test-changed ## Run lint, and every test if an uncommitted change can affect one | commit前にlintを実行し、テストに関わる変更があれば全テストも実行

# The executable is built, and events are held on it, for a release: see the tenkacloud-*-acceptance targets.
ci-local: ## Validate the problems, run lint and every test, and build the interfaces | 問題の検証、lint、全テスト、画面のbuildを実行
	git fetch --no-tags origin main:refs/remotes/origin/main
	$(MAKE) validate-problems
	$(MAKE) lint
	$(MAKE) test
	$(MAKE) build

# ===== Lint / Fix | Lint / 修正 =====
.PHONY: lint lint-md lint-format fix fix-md fix-format
# Both are single programs for this machine. The build tool fetches them once, pinned by digest.
MARKDOWN := $(BUILD) tool rumdl check --no-cache --include '**/*.md'
SCRIPTS := $(BUILD) tool biome check

lint: lint-md lint-format ## Check Markdown and scripts | Markdownとscriptを検査
fix: fix-md fix-format ## Fix all automatically repairable lint issues | lint可能な問題を一括修正

lint-md: ## Check Markdown conventions | Markdown規約を検査
	$(MARKDOWN)
lint-format: ## Check the format and rules of scripts with Biome | Biomeでscriptの書式と規則を検査
	$(SCRIPTS) --error-on-warnings
fix-md: ## Automatically fix Markdown violations | Markdown規約違反を自動修正
	$(MARKDOWN) --fix
fix-format: ## Automatically format code with Biome | Biomeでcode formatを自動修正
	$(SCRIPTS) --write

# ===== Problem catalog validation | 問題カタログ検証 =====
.PHONY: validate-problems

# Acquisition uses the platform-owned schema and validates bilingual README files without executing pack scripts.
validate-problems: ## Verify selected immutable catalog snapshots | 選択した問題snapshotの固定版とdigestを検証
	$(BUILD) catalog validate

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
.PHONY: tenkacloud tenkacloud-package tenkacloud-acceptance tenkacloud-workers-acceptance tenkacloud-service-acceptance
# On Linux the C library is linked in. Otherwise the executable would only start where that library
# is at least as new as on the machine that built it.
ifeq ($(shell uname -s),Linux)
STATIC_TARGET := $(shell uname -m)-unknown-linux-musl
endif
tenkacloud: rust-installed ## Build the single-executable host with its interfaces and catalog | 画面と問題カタログを含む単一実行ファイルをビルド
	@[ -z "$(STATIC_TARGET)" ] || command -v musl-gcc > /dev/null || { echo "The executable is linked statically with musl-gcc. Install it first, on Debian and Ubuntu with: sudo apt install musl-tools" >&2; exit 1; }
	$(if $(STATIC_TARGET),cd rust && rustup target add $(STATIC_TARGET))
	$(BUILD) interfaces
	$(BUILD) service .tenkacloud/worker
	$(BUILD) simulator .tenkacloud/simulator
	cd rust && TENKACLOUD_ASSETS="$(CURDIR)/.tenkacloud" TENKACLOUD_WORKER="$(CURDIR)/.tenkacloud/worker" TENKACLOUD_SIMULATOR="$(CURDIR)/.tenkacloud/simulator" cargo build --release --locked --package tenkacloud $(if $(STATIC_TARGET),--target $(STATIC_TARGET))
	$(if $(STATIC_TARGET),install -D rust/target/$(STATIC_TARGET)/release/tenkacloud rust/target/release/tenkacloud)
tenkacloud-package: ## Pack that executable with its licenses and a checksum (OUTPUT=.cache/release) | 単一実行ファイルをライセンス表記とchecksum付きで梱包
	$(BUILD) package rust/target/release/tenkacloud "$(or $(OUTPUT),.cache/release)"
tenkacloud-acceptance: ## Hold a test competition on that executable (ARGS="--simulator --docker" for more) | 単一実行ファイルで試験大会を開く
	cd rust && cargo run --locked --package tenkacloud --example acceptance -- target/release/tenkacloud $(ARGS)
WORKERS_RUNTIME := $(CURDIR)/.cache/workers-runtime
tenkacloud-workers-acceptance: ## Hold it on the Workers that the executable writes (Linux x64, uses Docker) | 単一実行ファイルが書き出すWorkersで試験大会を開く
	scripts/workers-runtime.sh $(WORKERS_RUNTIME)
	cd rust && TENKACLOUD_SQLD=$(WORKERS_RUNTIME)/sqld cargo test --locked --package tenkacloud-replica --test turso -- --include-ignored
	$(MAKE) tenkacloud-acceptance ARGS="--workerd $(WORKERS_RUNTIME)/workerd --sqld $(WORKERS_RUNTIME)/sqld $(ARGS)"
	$(MAKE) tenkacloud-acceptance ARGS="--workerd $(WORKERS_RUNTIME)/workerd $(ARGS)"
tenkacloud-service-acceptance: ## Hold it on the executable as the shared service of a container (Linux x64, uses Docker) | 単一実行ファイルを共有サービスとして起動して試験大会を開く
	scripts/workers-runtime.sh $(WORKERS_RUNTIME)
	$(MAKE) tenkacloud-acceptance ARGS="--sqld $(WORKERS_RUNTIME)/sqld $(ARGS)"

.PHONY: simulator-update
simulator-update: ## Name the newest release of TenkaCloudSimulator in simulator.json | 同梱するTenkaCloudSimulatorを最新の正式版に変更
	$(BUILD) simulator-update

.PHONY: local down local-reset local-clear page
# The same host as in a released executable, with the interfaces and the problems of this checkout,
# and with its state in .tenkacloud. LOCAL_ARGS=--no-build starts what was built last.
LOCAL_HOST := TENKACLOUD_HOME="$(CURDIR)/.tenkacloud" $(LOCAL_EXECUTABLE)
$(LOCAL_EXECUTABLE):
	@echo "The executable is not built yet. Run make local-build first." >&2; exit 1
rust/target/release/tenkacloud:
	@echo "The executable is not built yet. Run make tenkacloud first." >&2; exit 1
.PHONY: local-build rust-installed
rust-installed:
	@command -v cargo > /dev/null || { echo "TenkaCloud is built with Rust. Install it as https://rustup.rs says, then run this again." >&2; exit 1; }
local-build: rust-installed
	@$(BUILD) catalog download "$(CATALOG_SOURCES)"
	@$(BUILD) interfaces --summary
	@$(BUILD) simulator .tenkacloud/simulator
	@cd rust && TENKACLOUD_ASSETS="$(CURDIR)/.tenkacloud" TENKACLOUD_SIMULATOR="$(CURDIR)/.tenkacloud/simulator" cargo build --profile local --locked --package tenkacloud
local: $(if $(filter --no-build,$(LOCAL_ARGS)),$(LOCAL_EXECUTABLE),local-build) ## Start the unified local competition console | ローカル競技コンソールを起動
	@$(LOCAL_HOST) start $(filter-out --no-build,$(LOCAL_ARGS))
down: $(LOCAL_EXECUTABLE) ## Stop owned local runtimes and preserve event data | 所有するローカル環境を停止し大会データを保持
	@$(LOCAL_HOST) down $(LOCAL_ARGS)
local-reset: $(LOCAL_EXECUTABLE) ## Rotate the organizer key; preserve event and participant data | 主催者キーを再発行し大会・参加者データを保持
	@$(LOCAL_HOST) reset $(LOCAL_ARGS)
local-clear: $(LOCAL_EXECUTABLE) ## Confirm and clear local events, owned Docker data and the bundled Simulator | 確認後にローカルの大会と所有するDocker環境、同梱Simulatorのデータを消去
	@$(LOCAL_HOST) clear $(LOCAL_ARGS)
page: local-build ## Write a web page that holds an event inside the visitor's browser (OUTPUT=.cache/page PROBLEMS=id,…) | 訪問者のブラウザの中で大会を開くページを書き出す
	@$(BUILD) page .tenkacloud/page
	@$(LOCAL_HOST) cloud build --page .tenkacloud/page --problems "$(PROBLEMS)" --output "$(or $(OUTPUT),.cache/page)" $(if $(filter 1,$(PREVIEW)),--preview,)

# ===== Host in the cloud | クラウドで開催 =====
.PHONY: deploy destroy
# One executable in the operator's own account: on AWS Lambda (TO=aws) or on Cloudflare Workers
# (TO=cloudflare). It shows the account and what it creates there, and asks before it does so.
SERVICE ?= main
TO ?= aws
# AWS Lambda runs an executable for Linux. Elsewhere Docker builds that one, once the command knows
# where everything goes and has asked.
ifeq ($(TO)$(STATIC_TARGET),aws)
OPERATOR := $(LOCAL_EXECUTABLE)
FUNCTION := .cache/linux/tenkacloud
BUILD_FUNCTION := $(MAKE) linux-executable
else
OPERATOR := rust/target/release/tenkacloud
endif
.PHONY: linux-executable docker-running
docker-running:
	@docker info > /dev/null 2>&1 || { echo "AWS Lambda runs an executable for Linux, which Docker builds on this machine. Install or start Docker, then run this again." >&2; exit 1; }
linux-executable: local-build
	docker build --file docker/host/Dockerfile --target file --output $(dir $(FUNCTION)) .
deploy: $(if $(FUNCTION),docker-running local-build,catalog-download tenkacloud) ## Host in your own cloud account (TO=aws or cloudflare, SERVICE=main) | 自分のクラウドアカウントへデプロイして開催 (TO=aws か cloudflare、SERVICE=main)
	@$(OPERATOR) cloud deploy --name "$(SERVICE)" --to "$(TO)" $(if $(FUNCTION),--executable "$(FUNCTION)" --build "$(BUILD_FUNCTION)") $(ARGS)
destroy: $(OPERATOR) ## Delete that service from the account; its database stays | デプロイしたサービスをアカウントから削除 (データベースは残る)
	@$(OPERATOR) cloud remove --name "$(SERVICE)" --to "$(TO)" $(ARGS)

# ===== Problem deploy smoke test | 問題デプロイのスモークテスト =====
.PHONY: deploy-battles destroy-battles

# Deploys the templates of problems without an event, to try them and the permissions they need.
# BATTLES has no default, so that nothing is deployed by accident. Credentials come from
# AWS_ACCESS_KEY_ID and the like, the region from AWS_REGION.
#   make deploy-battles BATTLES="problems/battles/security-battle-royale" TEAM_SLUG=alpha
TEAM_SLUG ?= demo-team

deploy-battles: $(LOCAL_EXECUTABLE) ## Smoke-deploy selected problem templates to AWS | 指定した問題templateをAWSへsmoke deploy
	@$(LOCAL_EXECUTABLE) pack deploy $(BATTLES) --team="$(TEAM_SLUG)" $(ARGS)
destroy-battles: $(LOCAL_EXECUTABLE) ## Delete smoke-deployed problem stacks (WAIT_FOR_DELETE=true waits) | smoke deployした問題stackを削除
	@$(LOCAL_EXECUTABLE) pack destroy $(BATTLES) --team="$(TEAM_SLUG)" $(if $(filter true,$(WAIT_FOR_DELETE)),--wait) $(ARGS)
