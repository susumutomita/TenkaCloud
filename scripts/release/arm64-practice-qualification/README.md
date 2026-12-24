# 64 ビット上級編を組み立てて、遊んで、測る

公開前の候補を、固定した TenkaCloud と Simulator のコミットから組み立てる手順です。最後まで遊べることを確かめたのと同じファイルのサイズと SHA-256 を測ります。
成果物のアップロード、公開、再配布の承認はしません。秘密情報も使いません。

Ubuntu 22.04 の ARM64 ランナーに、次の 4 つを変更のない状態でチェックアウトして使います。Go はタグの有無で Simulator のバイナリを変えるため、タグは取得しません。

| ディレクトリ | 内容 |
| --- | --- |
| `product` | 測る TenkaCloud のコミット |
| `simulator` | 測る TenkaCloudSimulator のコミット |
| `unkernel-pinned` | `pithings/unkernel` の `8c60aa603a3e57e385b2abc7217702faf9a6cf81` |
| `source-kit` | レビュー済みの計測キットがある TenkaCloud の `d8a6094d516d78b81c71dab8ea68ed96f34aef95` |

| 順番 | スクリプト | すること |
| --- | --- | --- |
| 1 | `build-inputs.sh` | Simulator、ゲスト用プログラム、コンソールを組み立て、固定した外部ファイルを取得する |
| 2 | `stage.sh` | 固定した Debian パッケージからディスクを 2 回作り、一致を確かめて、本番と同じ配置にする |
| 3 | `play.sh` | 本物の Pages Function とサンドボックス付きの Chromium で、復旧、設定の読み戻し、再挑戦まで遊ぶ |
| 4 | `measure-sources.sh` | 同じビルドに対応する、署名付きの Debian ソースと上流のソースを集めて測る |

遊ぶ手順は、封印済みアーカイブの検証と同じ [`journey.mjs`](../arm64-practice-bridge/journey.mjs) です。片方だけで通る候補を作らないためです。

`measure-sources.sh` は、元の計測キットを変更せずに、`derive-source-kit.py` で今のコミット用のキットを作ります。
元のキットから変わる値は `source-kit-changes.json` に書いたものと、呼び出し側が渡すペイロードの固定値だけです。
Simulator を更新するときは、`go.sum`、リンクされた Go モジュール、通知、コンソールの 4 ファイルを測り直してこのファイルを更新します。値が実物と違うと、計測は途中で止まります。

`report.py` は、測ったファイルのサイズと SHA-256 だけを表示します。
