"""Offline TEST-ONLY materializer contracts. Do not construct a candidate or upload."""

import contextlib
import gzip
import hashlib
import importlib.util
import io
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile, ZipInfo

spec = importlib.util.spec_from_file_location("materializer", Path(__file__).with_name("arm64-practice-materials.py"))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)
H, TREE, BLOB, D = ("a" * 40, "b" * 40, "c" * 40, "d" * 64)
RAW = "inputs/runtime/test-only"


def pin(raw):
    return {"bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}


def plan():
    return {"format": 1, "scope": "assemble-reviewed-arm64-public-materials",
            "redistribution": "independently-reviewed-public-actions-artifacts",
            "packagerCommit": H, "packagerTree": TREE, "baseRecipeReviewSha256": D,
            "remainingInventorySha256": D, "closureReviewSha256": D, "toolsLockSha256": D,
            "expected": {"bytes": 1, "sha256": D, "manifestSha256": D, "reviewSha256": D},
            "transport": {"runId": 10, "runAttempt": 2, "jobId": 20, "artifactId": 30, "headSha": H,
                          "workflowPath": ".github/workflows/verify-cold-jammy-assembly-records.yml",
                          "workflowGitBlob": BLOB, "jobName": "Verify reviewed ARM64 native inputs", "bytes": 999, "sha256": D}}


def event():
    return {"GITHUB_ACTIONS": "true", "GITHUB_REPOSITORY": m.bridge.REPO, "GITHUB_REPOSITORY_ID": str(m.bridge.REPO_ID),
            "GITHUB_EVENT_NAME": "workflow_dispatch", "GITHUB_REF": m.bridge.MAIN, "GITHUB_REF_PROTECTED": "true",
            "GITHUB_JOB": m.JOB, "GITHUB_WORKFLOW_REF": f"{m.bridge.REPO}/{m.WORKFLOW}@{m.bridge.MAIN}",
            "GITHUB_SHA": H, "GITHUB_WORKFLOW_SHA": H, "ARM64_MATERIALS_MAIN_SHA": H, "RUNNER_OS": "Linux", "RUNNER_ARCH": "X64"}


class Materializer(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.root = Path(t.name).resolve()
        self.plan = plan()

    def approve(self):
        raw = m.emit(self.plan)
        return m.approval(raw, pin(raw)["sha256"])

    def test_requires_scope_and_independent_approval_not_a_source_verification_record(self):
        self.assertEqual(self.approve(), self.plan)
        with self.assertRaisesRegex(ValueError, "Missing independently reviewed"):
            m.approval(m.emit(self.plan), D)
        self.plan["redistribution"] = "internal-only"
        with self.assertRaisesRegex(ValueError, "not public"):
            self.approve()

    def test_same_default_off_main_context_only(self):
        m.hosted(self.plan, event())
        for key, value in (
                ("GITHUB_EVENT_NAME", "push"), ("GITHUB_REF_PROTECTED", "false"), ("ARM64_MATERIALS_MAIN_SHA", ""),
                ("RUNNER_ARCH", "ARM64"), ("GITHUB_REPOSITORY_ID", "9"), ("GITHUB_WORKFLOW_SHA", BLOB)):
            with self.subTest(field=key), self.assertRaisesRegex(ValueError, "protected main"):
                m.hosted(self.plan, {**event(), key: value})

    def test_known_inputs_reuse_the_exact_observed_inputs_not_a_release_archive(self):
        self.assertEqual(pin((m.KNOWN_ROOT / "remaining-public-inputs.lock.json.orig").read_bytes())["sha256"],
                         m.KNOWN_LOCK)
        known = m.known_sources()
        self.assertEqual(len(known), m.KNOWN_COUNT)
        self.assertEqual(sum(r["bytes"] for r in known.values()), 136039398)
        self.assertIn("console/data/unicode-13.0.0/UnicodeData.txt", known)
        self.assertIn("wasi/source/wasi-libc-3f7eb4c7.tar.gz", known)
        for rule in m.SLOTS.values():
            for prefix in rule["remainingPrefixes"]:
                self.assertTrue(any(name.startswith(prefix) for name in known), prefix)


    def acquisition(self):
        cli = m.KNOWN_ROOT / "acquire-materials.py"
        implementation = importlib.util.spec_from_file_location("acquire_test", cli)
        acquire = importlib.util.module_from_spec(implementation)
        implementation.loader.exec_module(acquire)
        return cli, acquire

    def test_acquisition_retries_only_transient_failures(self):
        _, acquire = self.acquisition()
        url = "https://snapshot.debian.org/archive/debian/fixture"
        busy = acquire.urllib.error.HTTPError(url, 503, "Backend.max_conn reached", {}, None)
        gone = acquire.urllib.error.HTTPError(url, 404, "Not Found", {}, None)
        good, short, wrong = b"source", b"sour", b"other!"
        tries = len(acquire.RETRY_DELAYS) + 1
        for replies, waits, error in (
                ([busy, short, good], 2, None), ([gone], 0, acquire.urllib.error.HTTPError),
                ([wrong], 0, ValueError), ([busy] * tries, tries - 1, acquire.urllib.error.HTTPError)):
            with self.subTest(replies=replies), tempfile.TemporaryDirectory() as directory, \
                    patch.object(acquire.time, "sleep") as sleep, \
                    patch.object(acquire.urllib.request, "build_opener") as opener:
                opener.return_value.open.side_effect = [
                    io.BytesIO(reply) if isinstance(reply, bytes) else reply for reply in replies]
                path = Path(directory, "fixture")
                with contextlib.nullcontext() if error is None else self.assertRaises(error):
                    acquire.https_source(url, path, pin(good))
                    self.assertEqual(path.read_bytes(), good)
                self.assertEqual((sleep.call_count, opener.return_value.open.call_count), (waits, len(replies)))

    def test_replay_helpers_resolve_original_default_without_network_or_workspace_write(self):
        cli, acquire = self.acquisition()
        self.assertEqual(acquire.measure.DEFAULT_LOCK, m.KNOWN_ROOT / "remaining-public-inputs.lock.json.orig")
        self.assertFalse((m.KNOWN_ROOT / "remaining-public-inputs.lock.json").exists())
        with patch.object(sys, "argv", [str(cli), "--check-lock"]), \
                patch.object(acquire, "https_source") as https, patch.object(acquire, "source_archive") as git_source, \
                contextlib.redirect_stdout(io.StringIO()) as console:
            acquire.main()
        https.assert_not_called()
        git_source.assert_not_called()
        self.assertIn(f"Verified pinned {m.KNOWN_COUNT}-input lock; no source acquired.", console.getvalue())

    def remaining(self, name, scope, items, claims=None, closure=None):
        path = self.root / name
        manifest = {"format": 1, "scope": scope, "target": m.ORIGINS,
                    "members": claims if claims is not None else {k: pin(v) for k, v in items.items()}}
        raw = m.emit(manifest)
        with gzip.open(path, "wb") as gz, tarfile.open(mode="w|", fileobj=gz, format=tarfile.USTAR_FORMAT) as tar:
            m.candidate.add(tar, m.INVENTORY, len(raw), io.BytesIO(raw))
            if closure is not None:
                closure_raw = m.emit(closure)
                m.candidate.add(tar, m.CLOSURE, len(closure_raw), io.BytesIO(closure_raw))
                self.plan["closureReviewSha256"] = pin(closure_raw)["sha256"]
            else:
                self.plan["closureReviewSha256"] = D
            for key, item in sorted(items.items()):
                m.candidate.add(tar, key, len(item), io.BytesIO(item))
        self.plan["remainingInventorySha256"] = pin(raw)["sha256"]
        return path, pin(path.read_bytes())

    def closure_fixture(self):
        # This entire ledger, both pack and runtime subjects, and all evidence
        # are deliberately fictitious. No tooling can attest real rights.
        items = {}
        bom = {"files": {}}
        target = {**m.ORIGINS, **{k: self.plan[k] for k in ("packagerCommit", "packagerTree")}}
        closure = {"format": 1, "scope": "independent-arm64-profile-source-closure", "profile": m.candidate.PROFILE,
                   "target": target, "baseRecipeReviewSha256": self.plan["baseRecipeReviewSha256"], "slots": {}}
        source_only = {}
        for slot, rule in m.SLOTS.items():
            subjects = {name: bom["files"].setdefault(name, pin(("TEST ONLY " + name).encode())) for name in rule["subjects"]}
            packs = {name: bom["files"].setdefault(name, pin(("TEST ONLY " + name).encode())) for name in rule["packs"]}
            names = [prefix + "test-fixture" for prefix in rule["remainingPrefixes"]]
            if slot == "recovery-wasi":
                for name, digest in m.CPYTHON_RUNTIME_SHA.items():
                    subjects[name]["sha256"] = digest
            if slot == "native-go-sqlite":
                names.extend(m.NCRUCES_REQUIRED)
                subjects["runtime/arm64-assets.json"]["sha256"] = m.NCRUCES_PAYLOAD_SHA
            for name in names:
                source_only[name] = ("TEST ONLY " + name).encode()
            evidence = m.scope_key(slot)
            result = {"format": 1, "scope": "reviewed-arm64-source-slot-evidence", "profile": m.candidate.PROFILE,
                      "slot": slot, "findings": {
                          question: {"decision": "covered-by-reviewed-materials",
                                     "materialRefs": list(m.WASI_EVIDENCE.get(slot, {}).get(question, (next(iter(packs)),))),
                                     "basis": "TEST ONLY source binding fixture, not an independently reviewed evidence file."}
                          for question in rule["questions"]}}
            items[evidence] = m.emit(result)
            closure["slots"][slot] = {"runtimeSubjects": subjects, "existingPacks": packs,
                                     "remainingMembers": {name: pin(source_only[name]) for name in names},
                                     "evidence": {"member": evidence, **pin(items[evidence])}}
            if slot == "recovery-wasi":
                closure["slots"][slot]["cpythonWasiSources"] = {
                    "identity": m.CPYTHON_WASI_IDENTITY, "externalMembers": m.CPYTHON_EXTERNAL}
            if slot == "native-go-sqlite":
                closure["slots"][slot]["ncrucesWasiSources"] = {
                    "identity": m.NCRUCES_WASI_IDENTITY,
                    "remainingMembers": {name: pin(source_only[name]) for name in m.NCRUCES_REQUIRED}}
        items.update(source_only)
        return closure, bom, items, {k: pin(v) for k, v in source_only.items()}

    def test_renamed_evidence_is_not_a_complete_review_even_with_digest_match(self):
        fixture = {"source/test-only.txt": b"test source"}
        known = {k: pin(v) for k, v in fixture.items()}
        path, expected = self.remaining("remaining-sources.tar.gz", m.KNOWN_SCOPE, fixture)
        with self.assertRaisesRegex(ValueError, "cannot be used"):
            m.verify_remaining(path, expected, self.plan, {}, known)

    def test_relabelled_same_historical_source_inventory_needs_actual_closure_evidence(self):
        closure, bom, _, known = self.closure_fixture()
        scope = "independently-reviewed-public-remaining-sources"
        items = {name: ("TEST ONLY " + name).encode() for name in known}
        path, stamp = self.remaining("no-closure.tar.gz", scope, items)
        with self.assertRaisesRegex(ValueError, m.CLOSURE):
            m.verify_remaining(path, stamp, self.plan, bom, known)
        path, stamp = self.remaining("unretained-closure.tar.gz", scope, items, closure=closure)
        with self.assertRaisesRegex(ValueError, "slot evidence is not retained"):
            m.verify_remaining(path, stamp, self.plan, bom, known)

    def test_full_scope_fixtures_require_prior_members_and_exact_uncompressed_bytes(self):
        closure, bom, items, known = self.closure_fixture()
        scope = "independently-reviewed-public-remaining-sources"
        path, stamp = self.remaining("right-shape.tar.gz", scope, items, closure=closure)
        m.verify_remaining(path, stamp, self.plan, bom, known)
        self.plan["closureReviewSha256"] = D
        with self.assertRaisesRegex(ValueError, "independently pinned exact-profile"):
            m.verify_remaining(path, stamp, self.plan, bom, known)
        path, stamp = self.remaining("wrong-member.tar.gz", scope, items, closure=closure)
        with self.assertRaisesRegex(ValueError, "dropped or substituted"):
            m.verify_remaining(path, stamp, self.plan, bom, {"different/test-only.txt": next(iter(known.values()))})
        key = next(iter(known))
        content = bytes([88]) + items[key][1:]
        path, stamp = self.remaining("tampered.tar.gz", scope, {**items, key: content},
                                     {k: pin(v) for k, v in items.items()}, closure=closure)
        with self.assertRaisesRegex(ValueError, "do not match"):
            m.verify_remaining(path, stamp, self.plan, bom, known)

    def test_slots_cannot_borrow_other_runtime_or_invent_missing_source_references(self):
        closure, bom, items, known = self.closure_fixture()
        scope = "independently-reviewed-public-remaining-sources"
        path, stamp = self.remaining("other-runtime.tar.gz", scope, items, closure=closure)
        bom["files"]["runtime/embedded-console.js"] = pin(b"test-only unrelated")
        with self.assertRaisesRegex(ValueError, "not grounded"):
            m.verify_remaining(path, stamp, self.plan, bom, known)
        closure, bom, items, known = self.closure_fixture()
        closure["slots"]["stock-console"]["remainingMembers"]["console/not-retained"] = None
        path, stamp = self.remaining("unknown-source.tar.gz", scope, items, closure=closure)
        with self.assertRaisesRegex(ValueError, "substituted source member mapping"):
            m.verify_remaining(path, stamp, self.plan, bom, known)

    def test_python_and_go_wasi_families_cannot_satisfy_each_others_slots(self):
        scope = "independently-reviewed-public-remaining-sources"
        closure, bom, items, known = self.closure_fixture()
        go_libc = next(path for path in m.NCRUCES_REQUIRED if "/wasi-libc-" in path)
        closure["slots"]["recovery-wasi"]["remainingMembers"][go_libc] = known[go_libc]
        p, stamp = self.remaining("go-wasi-in-python-slot.tar.gz", scope, items, closure=closure)
        with self.assertRaisesRegex(ValueError, "not Go SDK 27"):
            m.verify_remaining(p, stamp, self.plan, bom, known)
        closure, bom, items, known = self.closure_fixture()
        closure["slots"]["native-go-sqlite"]["ncrucesWasiSources"]["identity"] = m.CPYTHON_WASI_IDENTITY
        p, stamp = self.remaining("python-wasi-in-go-slot.tar.gz", scope, items, closure=closure)
        with self.assertRaisesRegex(ValueError, "not browser CPython"):
            m.verify_remaining(p, stamp, self.plan, bom, known)

    def test_referring_only_to_the_external_tar_is_not_python_wasi_family_evidence(self):
        closure, bom, items, known = self.closure_fixture()
        scope = "independently-reviewed-public-remaining-sources"
        name = m.scope_key("recovery-wasi")
        record = m.parse(items[name])
        record["findings"]["linked-libc-and-generated-headers"]["materialRefs"] = ["sources/external-inputs.tar"]
        items[name] = m.emit(record)
        closure["slots"]["recovery-wasi"]["evidence"] = {"member": name, **pin(items[name])}
        p, stamp = self.remaining("generic-python-reference.tar.gz", scope, items, closure=closure)
        with self.assertRaisesRegex(ValueError, "does not resolve the known gap"):
            m.verify_remaining(p, stamp, self.plan, bom, known)

    def test_mapped_python_external_archive_members_are_rehashed_without_extraction(self):
        name, source = "upstream/test-only-cpython", b"TEST ONLY exact CPython bytes"

        def tar(rows):
            out = io.BytesIO()
            with tarfile.open(mode="w", fileobj=out, format=tarfile.USTAR_FORMAT) as stream:
                for member, body in rows:
                    m.candidate.add(stream, member, len(body), io.BytesIO(body))
            out.seek(0)
            return out

        m.verify_cpython_external(tar([("upstream/test-only-other", b"test only"), (name, source)]),
                                  {name: pin(source)}, member_count=2)
        substitute = b"X" + source[1:]
        with self.assertRaisesRegex(ValueError, "do not match"):
            m.verify_cpython_external(tar([(name, substitute)]), {name: pin(source)}, member_count=1)
        with self.assertRaisesRegex(ValueError, "Missing mapped CPython"):
            m.verify_cpython_external(tar([("upstream/test-only-go-libc", source)]), {name: pin(source)}, member_count=1)

    def test_ustar_file_ancestor_conflicts_are_rejected_regardless_of_insertion_order(self):
        closure, bom, items, known = self.closure_fixture()
        scope = "independently-reviewed-public-remaining-sources"
        cases = [
            {"extra": b"a", "extra/child": b"b"}, {"extra/child": b"b", "extra": b"a"},
            {m.INVENTORY + "/child": b"reserved"}, {m.CLOSURE + "/child": b"reserved"},
            {m.scope_key("stock-console") + "/child": b"evidence ancestor"},
        ]
        for i, extras in enumerate(cases):
            with self.subTest(i=i):
                with self.assertRaisesRegex(ValueError, "ancestor collision"):
                    m.require_noncolliding([*items, *extras])
                data = {**items, **extras}
                p, stamp = self.remaining(f"collision-{i}.tar.gz", scope, data, closure=closure)
                with self.assertRaisesRegex(ValueError, "ancestor collision"):
                    m.verify_remaining(p, stamp, self.plan, bom, known)

    def test_new_source_cannot_be_retained_with_no_reviewed_slot_binding(self):
        closure, bom, items, known = self.closure_fixture()
        scope = "independently-reviewed-public-remaining-sources"
        items["another/unassigned.txt"] = b"TEST ONLY not connected to any slot"
        path, stamp = self.remaining("unassigned.tar.gz", scope, items, closure=closure)
        with self.assertRaisesRegex(ValueError, "lack an independently reviewed slot assignment"):
            m.verify_remaining(path, stamp, self.plan, bom, known)

    def test_evidence_must_resolve_each_profile_question_with_retained_references(self):
        closure, bom, items, known = self.closure_fixture()
        scope = "independently-reviewed-public-remaining-sources"
        name = m.scope_key("stock-console")
        data = m.parse(items[name])
        field = next(iter(data["findings"]))
        data["findings"][field]["materialRefs"] = ["not-in-reviewed-materials"]
        changed = m.emit(data)
        items[name] = changed
        closure["slots"]["stock-console"]["evidence"] = {"member": name, **pin(changed)}
        path, stamp = self.remaining("unresolved-question.tar.gz", scope, items, closure=closure)
        with self.assertRaisesRegex(ValueError, "does not resolve the known gap"):
            m.verify_remaining(path, stamp, self.plan, bom, known)

    def test_exact_raw_origin_does_not_accept_metadata_run_jobs_or_forks(self):
        source = self.plan["transport"]
        repo = {"full_name": m.bridge.REPO, "id": m.bridge.REPO_ID}
        path = source["workflowPath"]
        job = {"id": 20, "name": source["jobName"], "head_branch": "main", "head_sha": H, "run_id": 10, "run_attempt": 2,
               "runner_group_name": "GitHub Actions", "labels": ["ubuntu-22.04-arm"],
               "status": "completed", "conclusion": "success",
               "steps": [{"name": "Retain only approved public raw materials", "status": "completed", "conclusion": "success"}]}
        run = {"id": 10, "run_attempt": 2, "repository": repo, "head_repository": dict(repo),
               "event": "workflow_dispatch", "head_branch": "main", "head_sha": H, "path": path,
               "status": "completed", "conclusion": "success"}
        art = {"id": 30, "name": m.RAW_ARTIFACT, "digest": "sha256:" + D, "size_in_bytes": 999, "expired": False,
               "archive_download_url": m.release.API + "actions/artifacts/30/zip", "workflow_run":
                   {"id": 10, "head_sha": H, "head_branch": "main", "repository_id": m.bridge.REPO_ID,
                    "head_repository_id": m.bridge.REPO_ID}}
        api = {"actions/runs/10": run, "actions/runs/10/attempts/2/jobs": {"jobs": [job], "total_count": 1},
               "actions/artifacts/30": art, f"contents/{path}?ref={H}": {"type": "file", "path": path, "sha": BLOB}}

        def get(k, *, auth):
            self.assertTrue(auth)
            return api[k]

        self.assertEqual(m.raw_origin(self.plan, get), art["archive_download_url"])
        job["steps"][0]["name"] = "Measure sources"
        with self.assertRaisesRegex(ValueError, "no approved full-material upload"):
            m.raw_origin(self.plan, get)
        job["steps"][0]["name"] = "Retain only approved public raw materials"
        art["name"] = "keep-it-cold-arm64-assembly-records"
        with self.assertRaisesRegex(ValueError, "Not the independently approved"):
            m.raw_origin(self.plan, get)
        art["name"] = m.RAW_ARTIFACT
        run["head_repository"]["id"] = 9
        with self.assertRaisesRegex(ValueError, "protected workflow attempt"):
            m.raw_origin(self.plan, get)

    def test_no_extra_transport_members_symlinks_or_substitute_principal_zip(self):
        body = b"TEST ONLY data"
        reviewed = {"files": {"runtime/test-only": pin(body), **{n: r[2] for n, r in m.PRINCIPALS.items()}}}
        for variant in ("ok", "extra", "symlink", "missing"):
            path = self.root / (variant + ".zip")
            out = self.root / variant
            out.mkdir()
            with ZipFile(path, "w") as z:
                z.writestr("review.json", b"test only")
                z.writestr(m.bridge.TOOLS, b"test only")
                if variant != "missing":
                    row = ZipInfo(RAW)
                    if variant == "symlink":
                        row.create_system = 3
                        row.external_attr = 0o120777 << 16
                    z.writestr(row, body)
                if variant == "extra":
                    z.writestr("inputs/sources/TenkaCloud.tar.gz", b"must rebuild not receive hosts' bytes")
            self.plan["transport"].update(pin(path.read_bytes()))
            with patch.object(m, "verified_review", return_value=(reviewed, 1)), patch.object(m.bridge, "validate_tools"):
                if variant == "ok":
                    m.raw_zip(path, out, self.plan)
                    self.assertEqual((out / RAW).read_bytes(), body)
                else:
                    with self.assertRaises(ValueError):
                        m.raw_zip(path, out, self.plan)
                    self.assertFalse((out / RAW).exists())

    def test_git_principal_regenerates_the_exact_same_source_archive_and_denies_wrong_tree(self):
        repo = self.root / "test-repo"
        repo.mkdir()
        (repo / "LICENSE").write_text("TEST ONLY")
        git = ["git", "-C", str(repo), "-c", "user.name=TEST ONLY", "-c", "user.email=fixture@example.invalid"]
        env = {"PATH": os.environ["PATH"], "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1"}
        subprocess.run([*git, "init", "-q"], env=env, check=True)
        subprocess.run([*git, "add", "LICENSE"], env=env, check=True)
        subprocess.run([*git, "commit", "-qm", "TEST ONLY"], env=env, check=True)
        commit, tree = subprocess.check_output([*git, "rev-parse", "HEAD", "HEAD^{tree}"], env=env, text=True).split()
        tar = subprocess.check_output([*git, "-c", "tar.umask=0022", "archive", "--format=tar", "--prefix=TestProject/", commit], env=env)
        gzip_bytes = subprocess.check_output(["gzip", "-n", "-6"], input=tar, env=env)
        first, second = self.root / "first.tar.gz", self.root / "second.tar.gz"
        for dest in (first, second):
            m.git_principal(repo, "TestProject", pin(gzip_bytes), (commit, tree), dest)
        self.assertEqual(first.read_bytes(), second.read_bytes())
        with self.assertRaisesRegex(ValueError, "not locally present"):
            m.git_principal(repo, "TestProject", pin(gzip_bytes), (commit, BLOB), self.root / "should-not-exist")

    def test_wrong_assembly_tuples_cannot_reuse_a_browser_proof(self):
        raw = b"TEST ONLY review"
        good = {**m.ORIGINS, "packagerCommit": H, "packagerTree": TREE, "baseRecipeReviewSha256": D,
                "files": {"sources/external-inputs.tar": m.EXTERNAL, m.REMAINING: pin(b"TEST ONLY"),
                          **{name: row[2] for name, row in m.PRINCIPALS.items()}}}
        with patch.object(m.candidate, "review", return_value=(good, 1)):
            self.assertEqual(m.verified_review(raw, self.plan)[0], good)
            good["simulatorTree"] = TREE
            with self.assertRaisesRegex(ValueError, "Wrong origin/packager"):
                m.verified_review(raw, self.plan)

    def test_linux_ci_selector_includes_original_lock_and_workflow(self):
        repo = self.root / "test-path-selector"
        repo.mkdir()
        out = self.root / "test-output"
        git = ["git", "-C", str(repo), "-c", "user.name=TEST ONLY", "-c", "user.email=fixture@example.invalid"]
        env = {"PATH": os.environ["PATH"], "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1",
               "GITHUB_REPOSITORY": m.bridge.REPO, "GITHUB_BASE_REF": "main", "GITHUB_OUTPUT": str(out)}
        subprocess.run([*git, "init", "-q"], env=env, check=True)
        subprocess.run([*git, "commit", "--allow-empty", "-qm", "TEST ONLY"], env=env, check=True)
        script = Path(__file__).with_name("arm64-practice-preflight.sh").resolve()
        for rel in (m.WORKFLOW, "scripts/release/arm64-practice-materials-inputs/remaining-public-inputs.lock.json.orig"):
            base = subprocess.check_output([*git, "rev-parse", "HEAD"], env=env, text=True).strip()
            path = repo / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("TEST ONLY")
            subprocess.run([*git, "add", rel], env=env, check=True)
            subprocess.run([*git, "commit", "-qm", "TEST ONLY path detection"], env=env, check=True)
            out.unlink(missing_ok=True)
            subprocess.run(["bash", script, "pull_request", base], cwd=repo, env=env, check=True)
            self.assertEqual(out.read_text().splitlines(), ["tests=true"])

    def test_missing_last_member_never_calls_candidate_builder(self):
        raw = self.root / "raw"
        raw.mkdir()
        (raw / "review.json").write_bytes(b"TEST ONLY")
        (raw / m.bridge.TOOLS).write_bytes(b"TEST ONLY")
        bom = {"files": {"runtime/test-only": pin(b"missing")}}
        with patch.object(m.candidate, "packager_identity", return_value=(H,TREE)), \
                patch.object(m, "verified_review", return_value=(bom,1)), patch.object(m.bridge, "validate_tools"), \
                patch.object(m.bridge, "seal") as seal:
            with self.assertRaisesRegex(ValueError, "not available"):
                m.assemble(raw, self.root / "sim", self.root / "out", self.plan)
            seal.assert_not_called()
        self.assertFalse((self.root / "out").exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
