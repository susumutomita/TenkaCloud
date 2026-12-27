# TenkaCloud — 競技者向け事前セットアップ

## `competitor-bootstrap.yaml`

[`competitor-bootstrap.yaml`](./competitor-bootstrap.yaml) は、TenkaCloud から問題を
配置する競技者 AWS アカウントで、事前に 1 回実行する CloudFormation テンプレートです。
公開済みの運営画面がこの場所の URL を案内するため、ファイルの場所は変えません。

運営側に必要な AWS ユーザーやロールは、`tenkacloud cloud aws-operator` が出力する別のテンプレートで作ります。
[クラウドごとのアクセス設計](../../docs/architecture/cloud-access.md)に、誰が何にアクセスできるかをまとめています。

競技者アカウントの初期設定は、これまでの 2 つの方法を使います。

- **AWS Organizations を利用する場合:** 管理者が service-managed StackSets で対象アカウントや OU へ一括配布する
- **Organizations を利用しない場合、または組織外のアカウント:** 各アカウントの所有者が個別に CloudFormation スタックを作成する

どちらも同じテンプレート、3 つのパラメータ、Competitor Accounts の登録・検証を使います。
問題本体の CloudFormation テンプレートは [TenkaCloudChallenge](https://github.com/susumutomita/TenkaCloudChallenge) にあります。

## セットアップ前に受け取る値

運営者は **Competitor Accounts** の **Add account** または **Bulk import** で
競技者アカウントを登録し、表示された次の値をアカウント所有者へ共有します。
登録だけでは IAM ロールは作成されません。

| パラメータ | 使用する値 |
| --- | --- |
| `TenkaCloudAccountId` | TenkaCloud 運営側の AWS アカウント ID（12 桁）。`tenkacloud cloud deploy` の `--aws-account` に渡した値 |
| `ExternalId` | 組織ごとに 1 つの secret（16 文字以上） |
| `RoleName` | 登録画面に表示された正確なロール名 |

画面の `RoleName` をテンプレートのデフォルト値で置き換えないでください。
ExternalId をリポジトリ、チケット、公開テンプレート、コマンド履歴へ残さないでください。

ExternalId は、サービスの鍵から組織ごとに決まります。表示を閉じた場合は、別のアカウントを
登録すると同じ値をもう一度表示します。登録したばかりで大会に使っていないアカウントなら、
登録を削除して登録し直しても同じ値になります。**Verify** が失敗したときは、値を作り直さず、
競技者アカウントのロールに設定した値と、サービスの鍵を確認してください。

## Organizations を利用しない場合

1. アカウント所有者が、上記テンプレートをダウンロードし、競技者アカウントの
   CloudFormation で **Upload a template file** を選ぶ。
2. 運営者から受け取った 3 つの値を入力し、名前付き IAM リソースの作成を確認する。
   bootstrap 用のリージョンは、そのアカウントで 1 つだけ選ぶ。
3. `CREATE_COMPLETE` と Outputs の `RoleArn` を確認し、運営者へ完了を伝える。
4. 運営者が TenkaCloud の **Verify** で接続を確認する。

アカウントごとに同じ手順を繰り返します。Organizations、StackSets 用の実行ロール、
信頼されたアクセスの設定は不要です。

## Organizations で一括配布する場合

1. Organizations の全機能と、CloudFormation StackSets の信頼されたアクセスを確認する。
   管理アカウント、または登録済みの委任管理者から実行する。
2. 競技者用の対象アカウントと OU を選ぶ。TenkaCloud 運営側や無関係なアカウントは含めない。
3. **Service-managed permissions** の StackSet を作成し、同じ
   `competitor-bootstrap.yaml` と上記 3 つの値を指定する。
   自動配布は無効にし、選択した対象へ 1 リージョンだけに配布する。
4. StackSet の操作結果とアカウントごとの成功を確認する。
5. 未登録のアカウント ID を **Bulk import** で登録し、**Verify all** で接続を確認する。
   1 回の登録は 50 件まで。登録済みの行は重複として扱われ、他の行は続けて登録できる。

既存の個別スタックがあるアカウントへ、同名ロールを作る StackSet を重ねて配布しないでください。

## アカウントとリージョン

チームには別々の AWS アカウント、または同じアカウントの別リージョンを割り当てられます。
IAM ロールはアカウント全体のリソースなので、競技者 bootstrap は各アカウントの
**1 リージョンにだけ作成**します。問題の配置先リージョンを増やしても再作成は不要です。
同一アカウントでは IAM などの共通リソースも共有するため、問題ごとの権限と分離を確認してください。

## TenkaCloud と同じアカウントで試す場合

主催者が自分で試すときは、TenkaCloud を置いた AWS アカウントも競技者アカウントとして登録できます。
登録画面が危険を説明するので、読んで理解したうえで **理解して追加** を押します。そのあとの手順は、
別のアカウントを使うときと同じです。一括登録では追加できません。

ほかの人が参加する大会には使わないでください。別のリージョンに置いても、権限は分かれません。

- 問題のサーバーから、TenkaCloud の鍵とデータベースのトークンを読めることがあります。
  Session Manager を使うサーバーの標準のポリシー `AmazonSSMManagedInstanceCore` は、
  同じアカウントの Parameter Store をすべて読めるためです。
- 配置ロールを同じアカウントに作るので、TenkaCloud 自身も、そのロールを通して
  アカウントの管理者と同じことができるようになります。

試し終わったら、問題の環境を撤収し、bootstrap スタックを削除します。

## 付与する権限と撤回

作成する配置ロールには、問題のリソースを作成・削除するための `AdministratorAccess` を付与します。
信頼先は運営側のアカウント ID と必須の `sts:ExternalId` に限定し、セッションは最大 1 時間です。
環境識別用のタグと表示されたロール名も維持します。この例外をアプリの実行ロールや
参加者ロールへ広げないでください。TenkaCloud 運営側のアカウントへ配置してよいのは、
上の「TenkaCloud と同じアカウントで試す場合」だけです。

撤回する前に、そのロールを使う問題リソースの削除を完了します。個別設定では bootstrap
スタックを削除します。StackSets では対象インスタンスを **スタックを保持せずに削除**し、
結果を確認します。登録行だけの削除や StackSet の定義だけの削除では、IAM ロールは消えません。
発行済みの STS 認証情報は期限まで有効な場合があります。
