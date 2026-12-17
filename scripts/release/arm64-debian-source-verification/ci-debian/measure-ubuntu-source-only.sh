#!/usr/bin/env bash
# Standalone protected Ubuntu CI step. Run after browser stage on the SAME runner.
# No deploy/login/publish. Never add publishing secrets to this job.
set -euo pipefail
umask 077
verifier=()
if [[ "$#" -eq 10 && ("$9" == --noble-gpgv || "$9" == --jammy-gpgv) ]]; then
  verifier=("$9" "$(realpath -- "${10}")")
elif [[ "$#" -ne 8 ]]; then
  echo 'usage: measure-ubuntu-source-only.sh QA_DISK_DIR ROUTED_GAME_DIR TESTED_RUNTIME_DIR BUILD_INPUT_DIR PRODUCT_DIR QA_PRODUCT_SHA QA_PRODUCT_TREE SIMULATOR_DIR [--noble-gpgv PATH | --jammy-gpgv PATH]' >&2
  exit 2
fi
[[ ${CI:-false} == true && ${RUNNER_OS:-} == Linux && -n ${RUNNER_TEMP:-} ]]
grep -Eq '^ID="?ubuntu"?$' /etc/os-release
KIT="$(dirname "$(realpath "$0")")"
QA="$(realpath "$1")"; GAME="$(realpath "$2")"; RUNTIME="$(realpath "$3")"
BUILD="$(realpath "$4")"; PRODUCT="$(realpath "$5")"
QA_COMMIT="$6"; QA_TREE="$7"; SIM="$(realpath "$8")"
SIM_COMMIT=3db2a08c04175af48f28bb7baeb2adcd7fea255f
SIM_TREE=36eca85acd6bb6237a8ff640a86ae93ba404b8ef
TMP="$(realpath "$RUNNER_TEMP")"
for p in "$QA" "$GAME" "$RUNTIME" "$BUILD"; do
  [[ "$p" == "$TMP/"* && -d "$p" ]] || { echo 'Only same-runner temporary inputs are permitted' >&2; exit 1; }
done
[[ "$RUNTIME" == "$GAME/"* ]]
[[ "$QA_COMMIT" =~ ^[a-f0-9]{40}$ ]]
[[ "$QA_TREE" =~ ^[a-f0-9]{40}$ ]]
mkdir -p "$TMP"
WORK="$(mktemp -d "$TMP/cold-arm64-source-only.XXXXXX")"
mkdir "$WORK/home"
# No inherited provider env, git credentials, Python startup configuration or
# Go toolchain auto-download. Use checkout persist-credentials:false in this job.
clean=(env -i "PATH=$PATH" "HOME=$WORK/home" LC_ALL=C TZ=UTC GOTOOLCHAIN=local GOENV=off \
       GIT_TERMINAL_PROMPT=0 GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null PYTHONDONTWRITEBYTECODE=1)
[[ $("${clean[@]}" git -C "$PRODUCT" rev-parse HEAD) = "$QA_COMMIT" ]]
[[ $("${clean[@]}" git -C "$PRODUCT" rev-parse HEAD^{tree}) = "$QA_TREE" ]]
[[ $("${clean[@]}" git -C "$SIM" rev-parse HEAD) = "$SIM_COMMIT" ]]
[[ $("${clean[@]}" git -C "$SIM" rev-parse HEAD^{tree}) = "$SIM_TREE" ]]

pin=ab64c39f32712058c6fc79df6903cc8217491d8c5d84d7bf34063fc3cd8c8519
"${clean[@]}" python3 -B "$KIT/pack_handoff.py" --manifest-sha256 "$pin" \
  | grep -F '9b0fd73c81ced1eee81b763c3c7f2fdb2cbd2a42c4358885ab3a60f181da8d7f' >/dev/null
printf '%s  %s\n' b8a127b0cdbc1e59935174cdb6f087fd27ea2f01eeb1e2ab27a9e055b5e743a2 \
  "$KIT/linked-sqlite-and-npm-sources-addendum.json" | sha256sum -c -

"${clean[@]}" python3 -B - "$QA" "$GAME" "$RUNTIME" "$BUILD" "$KIT" "$QA_COMMIT" "$SIM_COMMIT" "$SIM" \
  "$WORK/runtime-inputs.json" "${verifier[0]:-}" <<'PY'
from pathlib import Path
import hashlib,json,mmap,os,re,stat,subprocess,sys

q,g,r,b,k=map(Path,sys.argv[1:6])
p_sha,sim_sha=sys.argv[6:8]
sim=Path(sys.argv[8])
out=Path(sys.argv[9])
jammy=sys.argv[10]=="--jammy-gpgv"
sys.path.insert(0,str(k)) # pack_handoff verified the exact helper bytes above.
from verify_debian_release_gpgv import sha256_stream
h=re.compile(r"[a-f0-9]{64}")
def need(ok,message):
    if not ok: raise SystemExit(message)
def regular(p):
    need(p.resolve()==p and stat.S_ISREG(p.lstat().st_mode),f"Expected regular path: {p.name}")
    return p
def sha(p):
    with regular(p).open("rb") as f:return sha256_stream(f,os.fstat(f.fileno()).st_size)
def small(p,limit=256*1024):
    need(regular(p).stat().st_size<=limit,f"Unexpected metadata length: {p.name}")
    return p.read_bytes()
M=1024**2
review=json.loads(small(k/"remaining-source-evidence.json"))
sqlite=json.loads(small(k/"linked-sqlite-and-npm-sources-addendum.json"))["simulatorEmbeddedSqlite"]["measuredWasm"]["embed/sqlite3.wasm"]
disk=json.loads(small(q/"qa-disk.json"))
image=q/"debian-awscli.erofs"
need(disk["kind"]=="qa-only-debian-awscli-arm64" and disk["twoIndependentBuildsMatch"] is True and
     type(disk["bytes"]) is int and 77791232<disk["bytes"]<=160*M and
     h.fullmatch(disk["sha256"]) and disk["bytes"]==regular(image).stat().st_size and
     sha(image)==disk["sha256"],"Native disk receipt differs")
disk_map=json.loads(small(g/"arm64-disk-manifest.json"))
def join_parts(directory, hashes, suffix, size, want):
    need(type(size) is int and 0<size<=160*M and h.fullmatch(want)
         and isinstance(hashes,list) and len(hashes)==(size+4*M-1)//(4*M),"Invalid part inventory")
    value=hashlib.sha256()
    n=0
    for part in hashes:
        need(isinstance(part,str) and h.fullmatch(part),"Invalid part digest")
        f=regular(directory/(part+suffix))
        need(f.stat().st_size==min(4*M,size-n),"Invalid part length")
        d=f.read_bytes()
        need(hashlib.sha256(d).hexdigest()==part,"Part bytes differ")
        value.update(d)
        n+=len(d)
    need(n==size and value.hexdigest()==want,"Assembled digest differs")
need(disk_map["byteLength"]==disk["bytes"],"Browser disk size does not match native build")
join_parts(g/"arm64-parts",disk_map["hashes"],".part",disk["bytes"],disk["sha256"])

blob=small(r/"arm64-assets.json")
manifest=json.loads(blob)
pin={"bytes":len(blob),"sha256":hashlib.sha256(blob).hexdigest()}
if jammy:
    need((disk["bytes"],disk["sha256"])==(112340992,"1ad01b3ef9d310ad603b8d8e4165c8a798ab98c43b3c3b21e16ea886fffee16e") and
         (pin["bytes"],pin["sha256"])==(2755,"bc0ac6c58c205104f957ceea9ba5ac02bb7f8f21fa0ce5e9e1152eb31c91871a"),
         "Jammy lane is not the exact browser-proven disk and payload")
expected=("export const manifestPin = "+json.dumps(pin,separators=(",",":"))+";\n").encode()
need(small(r/"runtime-pin.mjs")==expected,"Untested runtime selector pin")
names={"simulator","guest-seed","console-op","starter-controller.py","zip-arm64",
       "arm64-provision-repair-profile.sh","arm64-practice-aws-config"}
need(manifest["format"]==2 and set(manifest["files"])==names and
     not (r/"AWS-CLI-THIRD-PARTY-LICENSES.txt").exists(),"Need exact Debian CLI payload, never the vendor fallback")
for j,row in manifest["files"].items():
    join_parts(r/"parts",row["parts"],".bin",row["bytes"],row["sha256"])
need(set(p.name for p in (r/"parts").iterdir())==
     {p+".bin" for m in manifest["files"].values() for p in m["parts"]},"Unreferenced payload part")

go=review["go"]
need(sha(sim/"go.sum")==go["parentGoSumSha256"],"Simulator's Go lock changed")
verified={}
for n,p in go["binaries"].items():
    f=regular(b/n)
    need(sha(f)==manifest["files"][n]["sha256"],"Built binary not the one served: "+n)
    m=subprocess.check_output(["go","version","-m",str(f)],timeout=30,text=True)
    lines=m.splitlines()
    need(lines[0].split()[-1]==p["version"],"Go language/runtime version changed: "+n)
    fields=[x.split("\t")[1:] for x in lines[1:] if x.startswith("\t")]
    need(all(a[0]!="=>" for a in fields),"Unreviewed Go module replacement")
    mods={a[1]+"@"+a[2]:a[3] for a in fields if a[0]=="dep"}
    need(mods=={dep:go["moduleZips"][dep]["h1"] for dep in p["dependencies"]},
         "Go linked dependency closure differs: "+n)
    build=dict(a[1].split("=",1) for a in fields if a[0]=="build")
    need({"GOARCH":"arm64","GOOS":"linux","CGO_ENABLED":"0","vcs.modified":"false",
          "vcs.revision":sim_sha if n=="simulator" else p_sha}.items()<=build.items(),
         "Actual Go provenance differs: "+n)
    verified[n]={"sha256":manifest["files"][n]["sha256"],"moduleCount":len(mods),"vcsRevision":build["vcs.revision"]}

# Checking the module lock alone is not evidence of the exact embedded WASM.
with (b/"simulator").open("rb") as src,mmap.mmap(src.fileno(),0,access=mmap.ACCESS_READ) as elf:
    offset=0
    matches=0
    for i in range(128):
        ix=elf.find(b"\x00asm\x01\x00\x00\x00",offset)
        if ix<0:break
        offset=ix+8
        candidate=elf[ix:ix+sqlite["bytes"]]
        if len(candidate)==sqlite["bytes"] and hashlib.sha256(candidate).hexdigest()==sqlite["sha256"]:
            matches+=1
    else: raise SystemExit("WASM inventory exceeds bounded scan")
    need(matches==1,"Embedded Go SQLite WASM differs; re-audit actual source closure")

sdk=review["sdk"]
want=set(sdk["preferredWebPaths"])
have={f.relative_to(r/"sdk").as_posix() for f in (r/"sdk").rglob("*") if f.is_file()}
need(have==want and all(not f.is_symlink() for f in (r/"sdk").rglob("*")),"Expected exact browser SDK closure")
for f in sorted(want):
    need(sha(r/"sdk"/f)==sdk["measuredAllVendorDistEntries"][f]["sha256"],"SDK source pin drift: "+f)
for n,want_sha in review["npm"]["bundleDigests"].items():
    need(sha(r/n)==want_sha,"Stock embedded Console changed: "+n)
out.write_text(json.dumps({"disk":disk,"runtimePayloadManifest":pin,"binaries":verified,"sdkFiles":len(want),
    "goSqliteWasmSha256":sqlite["sha256"],"scope":"verified same-runner source-input tuple only","releaseReady":False})+"\n")
PY

# Generate notices from the actual immutable disk, not the staging image directory
# or the host apt installation. This deliberately fails on a QA-only placeholder.
FSCK="$QA/tools/vendor/toolchain/erofs-utils/bin/fsck.erofs"
[[ -x "$FSCK" && "$(realpath "$FSCK")" == "$FSCK" ]]
"${clean[@]}" "$FSCK" --extract="$WORK/guest" "$QA/debian-awscli.erofs"
"${clean[@]}" python3 -B "$KIT/guest_notices.py" --guest "$WORK/guest" \
  --before "$QA/before-1.tsv" --after "$QA/after-1.tsv" --output "$WORK/notices"
NOTICE=DEBIAN-AWSCLI-NOTICE.txt
if ! cmp -s "$WORK/notices/$NOTICE" "$RUNTIME/$NOTICE"; then
  echo 'Tested runtime notice is not from the final EROFS. Stage the generated notice before testing; do not modify the browser-verified runtime in place.' >&2
  echo "Generated candidate notice (not tested as delivered): $WORK/notices/$NOTICE" >&2
  exit 1
fi
notice_sha="$(sha256sum "$WORK/notices/$NOTICE" | cut -d ' ' -f1)"
"${clean[@]}" python3 -B "$KIT/assemble_debian.py" \
  --runtime "$RUNTIME" --simulator "$SIM" --simulator-tree "$SIM_TREE" \
  --debian-keyring-dir "$WORK/guest/usr/share/keyrings" --guest-notice-sha256 "$notice_sha" \
  "${verifier[@]}" --output "$WORK/external-inputs.tar" >"$WORK/external-inputs.receipt.json"

"${clean[@]}" python3 -B - "$WORK" "$notice_sha" "$KIT" <<'PY'
from pathlib import Path
import hashlib,json,sys
sys.path.insert(0,sys.argv[3])
from verify_debian_release_gpgv import sha256_stream
w=Path(sys.argv[1])
p=w/"external-inputs.tar"
v=json.loads((w/"external-inputs.receipt.json").read_text())
with p.open("rb") as f: sha=sha256_stream(f,854568960)
n=p.stat().st_size
assert v["profile"]=="debian-awscli-2.23.6-1-arm64" and v["files"]==556 and v["sha256"]==sha and v["bytes"]==n
assert v["releaseReady"] is False and n<=854568960  # independent bound, including <=8 MiB notice and tar round-up
r={"externalBytes":n,"externalSha256":sha,"externalMembers":556,"debianGuestNoticeSha256":sys.argv[2],
   "remainingGrossSourceCapBytes":1024**3-n,"minimumGrossRemainingBytes":219172864,
   "runtimeInputEvidenceSha256":hashlib.sha256((w/"runtime-inputs.json").read_bytes()).hexdigest(),
   "noticeMapSha256":hashlib.sha256((w/"notices/dpkg-notice-map.json").read_bytes()).hexdigest(),
   "metadataVerifier":v["metadataVerifier"],
   "scope":"external materials only; gross remaining is not an allowance to drop required inputs",
   "releaseReady":False}
(w/"source-only-review.json").write_text(json.dumps(r,sort_keys=True,indent=2)+"\n")
print(json.dumps(r))
PY
echo "Source-only receipt: $WORK/source-only-review.json"
