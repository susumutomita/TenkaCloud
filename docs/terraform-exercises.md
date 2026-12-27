# Terraform exercises (experimental)

`tenkacloud terraform` lets an organizer apply a reviewed Terraform configuration for one team. It is
**not connected** to events, the catalog, the participant portal or scoring, and it has not been tried
with a real kintone tenant.

## What it protects, and what it does not

- It is no sandbox. Terraform and its providers run as you. Use it for configurations and providers that
  you reviewed yourself, never for something that participants upload. A SHA-256 only shows that a file
  is the reviewed one, not that it is safe.
- Each combination of tenant, event, team, problem and generation has its own directory and state. These
  names give nobody any access. Separate the teams' accounts and rights in kintone yourself.
- Terraform sees nothing of your environment: no `TF_*`, cloud keys, proxy, `PATH` or personal settings.
  Only a kintone bundle gets `KINTONE_BASE_URL`, `KINTONE_USERNAME` and `KINTONE_PASSWORD`.
- **The state directory holds secrets**: the plan, the state and the logs `work/diagnostic-*.log`. Only you
  can read it, and no link may lead to it. Do not share, commit or paste any of it, and keep a private
  backup of the state.

## The bundle

A directory with `main.tf.json`, `.terraform.lock.hcl` and, for a provider, its reviewed
[filesystem mirror](https://developer.hashicorp.com/terraform/cli/config/config-file#filesystem_mirror) in
`mirror/`. Anything else, links included, is refused. Providers come from the mirror only, never from a
registry.

- `required_version` is exact, such as `= 1.14.8`.
- Resources are `terraform_data` with `input` only, and `kintone_app` with `name`, `description` and its
  complete `rights`.
- The kintone provider is `susumutomita/kintone` with an exact version. Its `provider` block stays empty.
- All values are literal. Expressions, variables, outputs, modules, data sources, backends and provisioners
  are refused.

## Try it without any service

Use the absolute path of the real Terraform executable, not of a shim such as mise's. The example has only
a built-in resource and changes nothing outside its state directory. Read the bundle before you take its
digest.

```bash
TF=/absolute/path/to/terraform
BUNDLE="$PWD/docs/assets/terraform-builtin"
BUNDLE_SHA=$(tenkacloud terraform digest --bundle "$BUNDLE")
TF_SHA=$(shasum -a 256 "$TF" | cut -d ' ' -f 1)
ROOT="$HOME/tenkacloud-terraform-state"
SCOPE=(--root "$ROOT" --tenant offline --event demo --team team1 --problem builtin --generation 1)
tenkacloud terraform prepare "${SCOPE[@]}" \
  --bundle "$BUNDLE" --reviewed-sha "$BUNDLE_SHA" --binary "$TF" --binary-sha "$TF_SHA"
tenkacloud terraform plan "${SCOPE[@]}"
tenkacloud terraform status "${SCOPE[@]}"
```

`plan` prints a SHA-256. Read the plan with `terraform show` in `$ROOT/<scopeId>/work`, where `status` shows
the `scopeId`, and then approve exactly this plan:

```bash
tenkacloud terraform apply "${SCOPE[@]}" --approve-plan <SHA-256>
```

For kintone, add `--endpoint https://your-tenant.cybozu.com` to `prepare`. `plan` and `apply` refuse another
endpoint, and `apply` another user than `plan`. Check first that administrators keep their rights, and
which pending settings of the app are deployed along with it.

## When it stops

- **A failed plan** changes nothing. Plan again.
- **A failed or interrupted apply** is never repeated, because what exists is unknown. Keep the state, and
  find out what was created. Do not start over with a new generation: that can create everything twice.
- **`operation.lock` stays** when the process dies. Remove it only when you know that no Terraform runs and
  what the last run did.
- There is no time limit, no reset and no destroy. Throwing the state away deletes nothing.
