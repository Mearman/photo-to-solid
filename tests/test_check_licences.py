"""Tests of scripts/check_licences.py.

Each directory of tests/fixtures/licences/ but base/ holds the cases of one rule in cases.json: the base bundle that they start from, a patch common to all, and the accepted and rejected cases, each a JSON merge patch (RFC 7396) that makes one change. A rejected case names the only rules that the checker may report for it. "each" expands a case over its axes: a list fills "{axis}" in the case, an object maps a name to a further patch, and a string names an axis under "axes".
"""

from __future__ import annotations

import base64
import copy
import hashlib
import importlib.util
import io
import itertools
import json
import pathlib
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from collections.abc import Callable, Iterator
from concurrent.futures import ThreadPoolExecutor
from typing import TypeAlias

ROOT = pathlib.Path(__file__).resolve().parent.parent
CHECKER = ROOT / "scripts" / "check_licences.py"
FIXTURES = ROOT / "tests" / "fixtures" / "licences"
COMPONENTS = FIXTURES / "architecture_components.json"

Json: TypeAlias = "dict[str, Json] | list[Json] | str | int | bool | None"
Object: TypeAlias = "dict[str, Json]"

spec = importlib.util.spec_from_file_location("check_licences", CHECKER)
assert spec is not None and spec.loader is not None
checker = importlib.util.module_from_spec(spec)
sys.modules["check_licences"] = checker  # dataclasses look their module up here
spec.loader.exec_module(checker)


def obj(value: Json) -> Object:
    assert isinstance(value, dict), value
    return value


def strings(value: Json) -> list[str]:
    assert isinstance(value, list), value
    return [str(item) for item in value]


def read(path: pathlib.Path) -> Object:
    value: Json = json.loads(path.read_text(encoding="utf-8"))
    return obj(value)


def merge(base: Json, patch: Json, keep: bool = False) -> Json:
    """Apply a JSON merge patch, in which null removes a member, or stays in place to act on a template later."""
    if not isinstance(patch, dict):
        return patch
    merged = dict(base) if isinstance(base, dict) else {}
    for key, value in patch.items():
        if value is None and not keep:
            merged.pop(key, None)
        else:
            merged[key] = merge(merged.get(key), value, keep)
    return merged


def fill(value: Json, words: dict[str, str]) -> Json:
    if isinstance(value, dict):
        return {str(fill(key, words)): fill(item, words) for key, item in value.items()}
    if isinstance(value, list):
        return [fill(item, words) for item in value]
    if isinstance(value, str):
        for axis, word in words.items():
            value = value.replace("{" + axis + "}", word)
    return value


def layers(patch: Object) -> Iterator[Object]:
    """The bases that a base extends, from the most general one."""
    if "extends" in patch:
        yield from layers(read(FIXTURES / "base" / f"{patch['extends']}.json"))
    yield {key: value for key, value in patch.items() if key != "extends"}


TEMPLATES = read(FIXTURES / "base" / "templates.json")


def expand(entry: Json) -> Object:
    """Lay an entry over the templates that it uses."""
    own = obj(entry)
    if "use" not in own:
        return obj(merge({}, own))
    under = expand(TEMPLATES[str(own["use"])])
    return obj(merge(under, {key: value for key, value in own.items() if key != "use"}))


def entries(manifest: Json) -> list[Json]:
    return [{"name": name, **expand(entry)} for name, entry in obj(manifest).items() if entry is not None]


def elf(kind: int, needed: list[str]) -> bytes:
    """A minimal 64-bit ELF file whose dynamic section names the needed libraries."""
    names = b"\0" + b"".join(name.encode() + b"\0" for name in needed)
    offsets = [names.index(b"\0" + name.encode() + b"\0") + 1 for name in needed]
    strings_at = 64 + 2 * 56
    dynamic_at = strings_at + len(names)
    dynamic = b"".join(struct.pack("<qQ", 1, offset) for offset in offsets) + struct.pack("<qQqQ", 5, strings_at, 0, 0)
    size = dynamic_at + len(dynamic)
    header = b"\x7fELF\x02\x01\x01" + bytes(9) + struct.pack("<HHIQQQIHHHHHH", kind, 62, 1, 0, 64, 0, 0, 64, 56, 2, 0, 0, 0)
    load = struct.pack("<IIQQQQQQ", 1, 4, 0, 0, 0, size, size, 4096)
    table = struct.pack("<IIQQQQQQ", 2, 4, dynamic_at, dynamic_at, 0, len(dynamic), len(dynamic), 8)
    return header + load + table + names + dynamic


def portable_executable(needed: list[str], delayed: list[str]) -> bytes:
    """A minimal 64-bit PE library whose import and delay-load tables name the libraries."""
    virtual, raw = 0x1000, 0x200
    names = b"".join(name.encode() + b"\0" for name in needed + delayed)
    imports_size, delays_size = 20 * (len(needed) + 1), 32 * (len(delayed) + 1)
    names_at = virtual + imports_size + delays_size
    places = [names_at + names.index(name.encode() + b"\0") for name in needed + delayed]
    imports = b"".join(struct.pack("<IIIII", 0, 0, 0, place, 0) for place in places[: len(needed)]) + bytes(20)
    delays = b"".join(struct.pack("<IIIIIIII", 1, place, 0, 0, 0, 0, 0, 0) for place in places[len(needed) :]) + bytes(32)
    body = imports + delays + names
    directories = bytearray(16 * 8)
    struct.pack_into("<I", directories, 8, virtual)
    struct.pack_into("<I", directories, 13 * 8, virtual + imports_size)
    optional = struct.pack("<H", 0x20B) + bytes(110) + bytes(directories)
    header = b"MZ" + bytes(58) + struct.pack("<I", 64) + b"PE\0\0" + struct.pack("<HHIIIHH", 0x8664, 1, 0, 0, 0, len(optional), 0x2022)
    section = b".idata\0\0" + struct.pack("<IIII", len(body), virtual, len(body), raw) + bytes(16)
    return (header + optional + section).ljust(raw, b"\0") + body


def bytecode(names: list[str]) -> bytes:
    """A minimal file of Android bytecode that defines the named classes and nothing else."""
    count = len(names)
    strings_at, types_at, classes_at, texts_at = 112, 112 + 4 * count, 112 + 8 * count, 112 + 40 * count
    texts, offsets = b"", []
    for name in names:
        offsets.append(texts_at + len(texts))
        described = f"L{name};".encode()
        texts += bytes([len(described)]) + described + b"\0"
    header = bytearray(112)
    header[:8] = b"dex\n039\0"
    struct.pack_into("<IIII", header, 0x38, count, strings_at, count, types_at)
    struct.pack_into("<II", header, 0x60, count, classes_at)
    return bytes(header) + struct.pack(f"<{count}I", *offsets) + struct.pack(f"<{count}I", *range(count)) + b"".join(struct.pack("<I", index) + bytes(28) for index in range(count)) + texts


def zipped(members: dict[str, bytes]) -> bytes:
    """An archive as Java and Android use it."""
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w") as made:
        for name, content in members.items():
            made.writestr(zipfile.ZipInfo(name), content)
    return out.getvalue()


def binary(description: Object) -> bytes:
    kind = description["format"]
    if kind == "dex":
        return bytecode(strings(description["classes"]))
    if kind == "package":
        return zipped({name: binary(content) if isinstance(content, dict) else str(content).encode() for name, content in obj(description["members"]).items()})
    if kind == "wasm":
        return b"\0asm\x01\0\0\0"
    assert kind == "elf" and isinstance(description["type"], int), description
    return elf(description["type"], strings(description["needed"]))


def archive(files: Object) -> bytes:
    """A source archive whose bytes depend on the files alone."""
    packed = io.BytesIO()
    with tarfile.open(fileobj=packed, mode="w") as out:
        for name, content in files.items():
            member = tarfile.TarInfo(name)
            member.size = len(str(content).encode())
            out.addfile(member, io.BytesIO(str(content).encode()))
    return packed.getvalue()


class Case:
    """One bundle with its manifests, written to a directory of its own."""

    def __init__(self, name: str, patch: Object, rules: set[str]) -> None:
        self.name, self.patch, self.rules = name, patch, rules

    def write(self, root: pathlib.Path) -> list[str]:
        """Write the case under root and return the checker's arguments. "$sha:" and "$sri:" stand for a file's digest."""
        case, bundle = self.patch, root / "bundle"
        if "archive" in case:
            packed = archive(obj(case["archive"]))
            digest = hashlib.sha256(packed).hexdigest()
            case = obj(json.loads(json.dumps(case).replace("$archive", digest)))
            kept = bundle / "evidence" / "archives" / str(case.get("archive_name", digest))
            kept.parent.mkdir(parents=True)
            kept.write_bytes(packed)
            if "archive_copy" in case:  # the same content under a digest that it does not have
                kept.with_name(str(case["archive_copy"])).write_bytes(packed)
        waiting: dict[pathlib.Path, str] = {}

        def put(path: pathlib.Path, content: Json) -> None:
            path.parent.mkdir(parents=True, exist_ok=True)
            written = content if isinstance(content, str) else json.dumps(content)
            if "$sri:" in written or "$sha:" in written:
                waiting[path] = written
            else:
                path.write_text(written, encoding="utf-8")

        files = {path: obj(file) for path, file in obj(case["files"]).items()}
        for path, file in files.items():
            (bundle / path).parent.mkdir(parents=True, exist_ok=True)
            if "binary" in file:
                (bundle / path).write_bytes(binary(obj(file["binary"])))
            else:
                put(bundle / path, file["text"])
        for path, content in obj(case["evidence"]).items():
            if path.endswith(".jar"):
                (bundle / "evidence" / path).parent.mkdir(parents=True, exist_ok=True)
                (bundle / "evidence" / path).write_bytes(zipped({name: str(text).encode() for name, text in obj(content).items()}))
            else:
                put(bundle / "evidence" / path, content)

        def resolve(value: str) -> str:
            value = re.sub(r"\$sri:([\w./-]+)", lambda match: "sha384-" + base64.b64encode(hashlib.sha384((bundle / match[1]).read_bytes()).digest()).decode(), value)
            return re.sub(r"\$sha:([\w./-]+)", lambda match: hashlib.sha256((bundle / match[1]).read_bytes()).hexdigest(), value)

        for file_path, unresolved in waiting.items():
            file_path.write_text(resolve(unresolved), encoding="utf-8")
        listed: list[Json] = []
        for path, file in files.items():
            extra = {key: value for key, value in file.items() if key not in ("text", "binary", "unlisted")}
            if not file.get("unlisted"):
                listed.append({"path": path, "sha256": hashlib.sha256((bundle / path).read_bytes()).hexdigest(), **extra})
        for path in strings(case.get("absent", [])):
            (bundle / path).unlink()
        fetches: list[Json] = [{"url": url, **obj(fetch)} for url, fetch in obj(case["fetches"]).items()]
        index = {**obj(case["index"]), "files": listed, "fetches": fetches}
        (bundle / "bundle.json").write_text(resolve(json.dumps(index)), encoding="utf-8")
        arguments = ["--bundle", str(bundle)]
        for flag, key in (("--manifest", "manifest"), ("--research-manifest", "research")):
            manifest = json.dumps({"schema": 1, "entries": entries(case.get(key, {}))})
            (root / f"{key}.json").write_text(resolve(manifest), encoding="utf-8")
            arguments += [flag, str(root / f"{key}.json")]
        if "legal_review" in case:
            (root / "support.json").write_text(json.dumps({"records": case["legal_review"]}), encoding="utf-8")
            arguments += ["--legal-review", str(root / "support.json")]
        return [*arguments, "--profile", str(case.get("profile", "shipped"))]


def run(arguments: list[str]) -> tuple[int, str, str]:
    done = subprocess.run([sys.executable, str(CHECKER), *arguments], cwd=ROOT, capture_output=True, text=True, check=False)
    return done.returncode, done.stdout, done.stderr


def cases(rule: str) -> list[Case]:
    """The cases of a rule, with every axis expanded."""
    source = read(FIXTURES / rule / "cases.json")
    found: list[Case] = []
    for verdict in ("accepted", "rejected"):
        for name, description in obj(source[verdict]).items():
            case = obj(description)
            # An axis given as a name is one that several cases share.
            shared = obj(source.get("axes", {}))
            axes = {axis: shared[values] if isinstance(values, str) else values for axis, values in obj(case.get("each", {})).items()}
            options = [[(axis, option) for option in (axis_values if isinstance(axis_values, list) else obj(axis_values))] for axis, axis_values in axes.items()]
            for choice in itertools.product(*options):
                words = {axis: str(option) for axis, option in choice}
                whole: Json = {}
                base = str(fill(case.get("base", source.get("base", "")), words))
                further = [obj(axes[axis])[str(option)] for axis, option in choice if isinstance(axes[axis], dict)]
                for patch in (*layers({"extends": base}), source.get("patch", {}), *further, case.get("patch", {})):
                    whole = merge(whole, fill(copy.deepcopy(patch), words), keep=True)
                rules = set(strings(case["rules"])) if verdict == "rejected" else set()
                manifests = {key: value for key, value in obj(whole).items() if key in ("manifest", "research")}
                found.append(Case(f"{verdict}: {fill(name, words)}", {**obj(merge({}, whole)), **manifests}, rules))
    return found


class CheckLicences(unittest.TestCase):
    maxDiff = None

    def judge(self, rule: str) -> None:
        """Run the checker on every case of a rule. It must report exactly the rules that the case names."""
        found = cases(rule)
        self.assertEqual({bool(case.rules) for case in found}, {True, False}, "a rule needs accepted and rejected cases")
        names = [case.name for case in found]
        self.assertEqual(len(names), len(set(names)), "two cases share a name")

        def check(case: Case) -> tuple[Case, int, str, str]:
            with tempfile.TemporaryDirectory(prefix="licence-case-") as directory:
                return case, *run(case.write(pathlib.Path(directory)))

        with ThreadPoolExecutor(8) as pool:
            for case, code, out, err in pool.map(check, found):
                with self.subTest(case.name):
                    self.assertEqual(code, 1 if case.rules else 0, out + err)
                    self.assertEqual({line.partition(": ")[0] for line in out.splitlines()}, case.rules, out)

    def test_territory(self) -> None:
        self.judge("territory")

    def test_strong_copyleft(self) -> None:
        self.judge("strong_copyleft")

    def test_weak_copyleft_module(self) -> None:
        self.judge("weak_copyleft_module")

    def test_purchased_kernel(self) -> None:
        self.judge("purchased_kernel")

    def test_commercial_default(self) -> None:
        self.judge("commercial_default")

    def test_host_provided(self) -> None:
        self.judge("host_provided")

    def test_compliance_bundle(self) -> None:
        self.judge("compliance_bundle")

    def test_excluded_tools(self) -> None:
        self.judge("excluded_tools")

    def test_restricted_checkpoints(self) -> None:
        self.judge("restricted_checkpoints")

    def test_lineage_disclosure(self) -> None:
        self.judge("lineage_disclosure")

    def test_lazy_weak_copyleft(self) -> None:
        self.judge("lazy_weak_copyleft")

    def test_mpl_ban(self) -> None:
        self.judge("mpl_ban")

    def test_bytecode(self) -> None:
        self.judge("bytecode")

    def test_build_only_dependencies(self) -> None:
        """A dependency on a crate that Cargo's feature resolution leaves out of the target's binaries reaches the gate as a build dependency, and only that one."""
        spec = importlib.util.spec_from_file_location("build_dist", ROOT / "scripts" / "build_dist.py")
        assert spec is not None and spec.loader is not None
        builder = importlib.util.module_from_spec(spec)
        sys.path.insert(0, str(ROOT / "scripts"))
        try:
            spec.loader.exec_module(builder)
        finally:
            sys.path.remove(str(ROOT / "scripts"))
        def resolved(dependencies: list[str]) -> Object:
            found = [{"id": name, "name": name, "version": "1.0.0"} for name in ["member", "shared", *dependencies]]
            deps = [{"pkg": name, "dep_kinds": [{"kind": None}]} for name in dependencies]
            nodes = [{"id": "member", "deps": [{"pkg": "shared", "dep_kinds": [{"kind": None}]}]}, {"id": "shared", "deps": deps}, *({"id": name, "deps": []} for name in dependencies)]
            return {"packages": found, "resolve": {"nodes": nodes}, "workspace_members": ["member"]}

        both = resolved(["first"])
        builder.merge_graphs(both, resolved(["second"]))
        self.assertEqual({name for name, _ in builder.reached(both)}, {"member", "shared", "first", "second"})
        packages = [{"id": name, "name": name, "version": "1.0.0"} for name in ("linked", "unlinked")]
        edges = [{"pkg": name, "dep_kinds": [{"kind": None}, {"kind": "dev"}]} for name in ("linked", "unlinked")]
        graph = {"packages": packages, "resolve": {"nodes": [{"id": "root", "deps": edges}]}}
        builder.mark_build_only(graph, {("linked", "1.0.0")})
        self.assertEqual([[kind["kind"] for kind in edge["dep_kinds"]] for edge in edges], [[None, "dev"], ["build", "dev"]])

    def test_research_profile(self) -> None:
        self.judge("research_profile")

    def test_undeclared_items(self) -> None:
        self.judge("undeclared_items")

    def test_integrity_pins(self) -> None:
        self.judge("integrity_pins")

    def test_status_enforced(self) -> None:
        self.judge("status_enforced")

    def test_every_ecosystem(self) -> None:
        self.judge("every_ecosystem")

    def test_declared_licence(self) -> None:
        self.judge("declared_licence")

    def test_fail_closed(self) -> None:
        self.judge("fail_closed")

    def test_rejected_lists_are_complete(self) -> None:
        # The names that the architecture lists for A-062, A-067, and A-153, against the axes of the cases.
        architecture = (ROOT / "ARCHITECTURE.md").read_text(encoding="utf-8")

        def definition(claim: str) -> str:
            section = architecture.partition(f"- {claim}: ")[2]
            return section.partition("- definition: ")[2].partition("\n")[0]

        tools = definition("A-062")
        for tool in checker.EXCLUDED_TOOLS:
            self.assertIn(tool.removesuffix("s"), tools)
        named = {name for name in re.findall(r"`([^`]+)`", tools) if not re.match(r"-D|A-\d|MPL", name)}
        self.assertEqual({name for name in named if checker.excluded_tool(name) is None}, set())
        checkpoints = definition("A-067").partition("The checkpoints are ")[2].partition(", plus any other")[0]
        for listed in re.split(r", and |, | and ports", checkpoints):
            if listed:
                self.assertTrue(any(pattern.search(re.sub(r" (?:models|while).*", "", listed).replace(" ", "-")) for pattern in checker.RESTRICTED_CHECKPOINTS.values()), listed)

    def judge_manifest(self, arguments: list[str], rules: set[str]) -> None:
        code, out, err = run([*arguments, "--manifest-only"])
        self.assertEqual({line.partition(": ")[0] for line in out.splitlines()}, rules, out + err)
        self.assertEqual(code, 1 if rules else 0, out + err)

    def committed(self, name: str) -> list[Object]:
        listed = read(ROOT / "manifests" / f"{name}.json")["entries"]
        assert isinstance(listed, list)
        return [obj(entry) for entry in listed]

    def test_committed_manifest(self) -> None:
        required = read(COMPONENTS)
        shipped_weight: Object = expand({"use": "shipped", "name": "added", "kind": "weight", "targets": ["linux"], "lineage": {"bases": {"none": "synthetic"}, "teachers": {"none": "synthetic"}, "datasets": ["photo-to-solid"]}})
        additions: dict[str, tuple[Object, str]] = {
            "territory": ({"clearance": {"territory": {"excludes": ["UK"]}}}, "A-014"),
            "strong copyleft": ({"licence": "GPL-3.0-only"}, "A-015"),
            "restricted checkpoint": ({"source": "https://huggingface.co/tencent/Hunyuan3D-2"}, "A-067"),
        }
        with tempfile.TemporaryDirectory(prefix="licence-manifest-") as directory:
            jobs: list[tuple[str, list[str], set[str]]] = []

            def add(name: str, manifest: str, changed: list[Object], rules: set[str]) -> None:
                path = pathlib.Path(directory, f"{len(jobs)}.json")
                path.write_text(json.dumps({"schema": 1, "entries": changed}), encoding="utf-8")
                deps = path if manifest == "deps" else ROOT / "manifests" / "deps.json"
                research = ["--profile", "research", "--research-manifest", str(path)] if manifest == "research" else []
                jobs.append((f"{manifest}: {name}", ["--manifest", str(deps), *research], rules))

            for manifest in ("deps", "research"):
                committed = self.committed(manifest)
                add("committed", manifest, committed, set())
                add("one entry twice", manifest, [*committed, committed[0]], {"schema"})
                for name in strings(required[manifest]):
                    add(f"without {name}", manifest, [entry for entry in committed if entry["name"] != name], {"components"})
                for name, (change, rule) in additions.items():
                    add(name, manifest, [*committed, obj(merge(shipped_weight, change))], {rule})
                # One entry of each status and kind stands for the others, since the need for a field depends on nothing else.
                samples = {(str(entry["status"]), str(entry["kind"])): entry for entry in committed}
                for sample in samples.values():
                    fields = ["name", "kind", "source", "targets", "status"]
                    fields += [] if sample["kind"] == "project" else ["licence", "clearance"]
                    fields += {"recorded": ["reason"], "shipped": ["delivery"]}.get(str(sample["status"]), [])
                    for field in fields:
                        without = {key: value for key, value in sample.items() if key != field}
                        add(f"{sample['name']} without {field}", manifest, [without if entry is sample else entry for entry in committed], {"schema"})
            with ThreadPoolExecutor(8) as pool:
                results = pool.map(lambda job: run([*job[1], "--manifest-only"]), jobs)
                for (name, _, rules), (code, out, err) in zip(jobs, results, strict=True):
                    with self.subTest(name):
                        # A missing entry also leaves dangling ancestors, and a missing licence unfinished ancestry.
                        reported = {line.partition(": ")[0] for line in out.splitlines()}
                        self.assertEqual(code, 1 if rules else 0, out + err)
                        self.assertTrue(rules <= reported <= rules | ({"A-096", "A-014", "A-034"} if rules & {"components", "schema"} else set()), out + err)

    def test_component_list(self) -> None:
        required = read(COMPONENTS)
        for manifest in ("deps", "research"):
            present = {str(entry["name"]) for entry in self.committed(manifest)}
            self.assertEqual(set(strings(required[manifest])) - present, set(), manifest)
        # Every package or model page that the architecture links, and every version that it states, is listed or excused.
        architecture = (ROOT / "ARCHITECTURE.md").read_text(encoding="utf-8")
        listed = [entry for entry in self.committed("deps") if entry["name"] in strings(required["deps"])]
        covered = {str(address).lower() for address in obj(required["pages"])}
        for entry in listed:
            covered |= {page.lower() for page in pages(str(entry["source"]))}
            covered |= {page.lower() for package in strings(entry.get("packages", [])) for page in package_pages(package)}
        self.assertEqual({page for page in pages(architecture) if page.lower() not in covered}, set())
        versions = {(str(entry["name"]).lower(), str(entry.get("version"))) for entry in listed}
        versions |= {(package.rpartition("/")[2].rpartition("@")[0].lower(), package.rpartition("@")[2]) for entry in listed for package in strings(entry.get("packages", []))}
        stated = set(re.findall(r"`([@\w./-]+)`(?:\]\([^)]*\))? \(?`?v?(\d+\.\d+(?:\.\d+)?(?:\+[\w.]+)?)", architecture)) - {tuple(str(item).split(" ")) for item in obj(required["versions"])}
        self.assertEqual({(name, version) for name, version in stated if (name.lower().rpartition("/")[2], version) not in {(known.rpartition("/")[2], at) for known, at in versions}}, set())

    def judge_built(self, bundle: pathlib.Path) -> set[str]:
        """What the checker reports for a built bundle, but for a package of the workspace without an entry. It gets that from the first task whose licence suite meets it (PLAN.md, T-002), and every other violation is a fault of the bundle."""
        without_entry = re.compile(r"undeclared: (evidence/Cargo\.lock: pkg:cargo/\S+ has no entry|pkg:cargo/\S+: is (linked|used by the build) without an entry.*)")
        code, out, err = run(["--manifest", str(ROOT / "manifests" / "deps.json"), "--bundle", str(bundle)])
        self.assertEqual(code, 1 if out else 0, out + err)
        return {line for line in out.splitlines() if not without_entry.fullmatch(line)}

    def judge_faults(self, built: pathlib.Path, faults: dict[str, tuple[Callable[[pathlib.Path], object], str]]) -> None:
        """Require that a built bundle passes and that a copy with any one fault breaks that fault's rule alone."""
        self.assertEqual(self.judge_built(built), set())
        for name, (change, rule) in faults.items():
            with self.subTest(name), tempfile.TemporaryDirectory(prefix="licence-fault-") as directory:
                copied = pathlib.Path(directory, "bundle")
                shutil.copytree(built, copied)
                change(copied)
                self.assertEqual({line.partition(": ")[0] for line in self.judge_built(copied)}, {rule})

    def build(self, tree: pathlib.Path, *arguments: str) -> None:
        """Build a bundle in `tree`. What the build prints must not come between a test's name and its outcome, which the verifier reads from one line, so only a failure shows it."""
        built = subprocess.run(["bash", "scripts/build_dist.sh", *arguments], cwd=tree, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        self.assertEqual(built.returncode, 0, built.stdout)

    def test_built_bundle(self) -> None:
        with tempfile.TemporaryDirectory(prefix="licence-built-") as directory:
            tree, listed = pathlib.Path(directory, "tree"), pathlib.Path(directory, "deps.json")
            manifest = read(ROOT / "manifests" / "deps.json")
            # The faults are in what Cargo builds, so the exact kernel, which a build system of its own makes, stays out.
            manifest["entries"] = [entry for entry in as_list(manifest["entries"]) if "module" not in obj(entry)]
            listed.write_text(json.dumps(manifest), encoding="utf-8")
            # Even a quiet clone of a commit that no branch holds prints advice, unless this setting stops it.
            subprocess.run(["git", "-c", "advice.detachedHead=false", "clone", "--quiet", "--shared", str(ROOT), str(tree)], check=True)
            self.build(tree, "linux", "--manifest", str(listed))
            built = tree / "dist" / "linux"
            library = next(str(obj(file)["path"]) for file in as_list(read(built / "bundle.json")["files"]) if str(obj(file)["path"]).endswith(".rlib"))
            compiled = pathlib.Path("evidence", "compiled", library)
            source = next(path for path in sorted((built / compiled / "sources").rglob("*.rs"))).relative_to(built).as_posix()
            self.judge_faults(
                built,
                {
                    "no file list of a compiler": (lambda bundle: shutil.rmtree(bundle / compiled), "undeclared"),
                    "a source file is not kept": (lambda bundle: (bundle / source).unlink(), "evidence"),
                    "no dependency graph": (lambda bundle: (bundle / "evidence" / "cargo-metadata.json").unlink(), "evidence"),
                    "a changed library": (lambda bundle: (bundle / library).write_bytes((bundle / library).read_bytes() + b"\n"), "integrity"),
                    "an unlisted file": (lambda bundle: (bundle / "unlisted.txt").write_text("x", encoding="utf-8"), "undeclared"),
                },
            )

    def test_linked_module(self) -> None:
        manifest = read(ROOT / "manifests" / "deps.json")
        manifest["entries"] = [entry for entry in as_list(manifest["entries"]) if not any(package.startswith("pkg:npm/") for package in strings(obj(entry).get("packages", [])))]
        with tempfile.TemporaryDirectory(prefix="licence-linked-") as directory:
            tree, listed = pathlib.Path(directory, "tree"), pathlib.Path(directory, "deps.json")
            listed.write_text(json.dumps(manifest), encoding="utf-8")
            subprocess.run(["git", "-c", "advice.detachedHead=false", "clone", "--quiet", "--shared", str(ROOT), str(tree)], check=True)
            self.build(tree, "pwa", "--manifest", str(listed))
            built = pathlib.Path(directory, "built")
            shutil.copytree(tree / "dist" / "pwa", built)
            # Terms of another version than the toolchain holds must stop the build, or the bundle would carry the wrong texts.
            for name in ("dlmalloc", "rust-standard-library"):
                with self.subTest(f"another version of {name}"):
                    changed = [{**obj(entry), "version": "0.0.1"} if obj(entry)["name"] == name else entry for entry in as_list(manifest["entries"])]
                    listed.write_text(json.dumps({**manifest, "entries": changed}), encoding="utf-8")
                    refused = subprocess.run(["bash", "scripts/build_dist.sh", "pwa", "--manifest", str(listed)], cwd=tree, capture_output=True, text=True, check=False)
                    self.assertNotEqual(refused.returncode, 0)
                    self.assertIn("0.0.1, but Rust's standard library holds", refused.stderr)
            module = next(path for path in sorted((built / "photo-to-solid").rglob("*.wasm"))).relative_to(built).as_posix()
            linked = pathlib.Path("evidence", "linked", f"{module}.map")
            objects = checker.linked_objects((built / linked).read_text(encoding="utf-8"))
            # The map holds a crate of the workspace, one of a registry, and the standard library, or the faults below would prove less.
            for part in ("crates/", "/registry/src/", "/rustlib/"):
                self.assertTrue(any(part in f"/{name}" for name in objects), objects)
            row = "       -        1        1         /w/vendor/other/libother.a(other.o):(other)\n"

            def drop_texts(name: str) -> Callable[[pathlib.Path], object]:
                def drop(bundle: pathlib.Path) -> None:
                    shutil.rmtree(bundle / "licences" / name)
                    index = read(bundle / "bundle.json")
                    index["files"] = [file for file in as_list(index["files"]) if not str(obj(file)["path"]).startswith(f"licences/{name}/")]
                    (bundle / "bundle.json").write_text(json.dumps(index), encoding="utf-8")

                return drop

            self.judge_faults(
                built,
                {
                    "no linker map": (lambda bundle: (bundle / linked).unlink(), "evidence"),
                    "a linked object without an entry": (lambda bundle: (bundle / linked).write_text((bundle / linked).read_text(encoding="utf-8") + row, encoding="utf-8"), "undeclared"),
                    "no texts of a linked crate": (drop_texts("js-sys"), "A-044"),
                    "no texts of the standard library": (drop_texts("rust-standard-library"), "A-044"),
                },
            )

    def test_effective_manifest(self) -> None:
        with tempfile.TemporaryDirectory(prefix="licence-effective-") as directory:
            path = pathlib.Path(directory, "effective.json")
            arguments = ["--manifest", str(ROOT / "manifests" / "deps.json"), "--profile", "research", "--effective-manifest", str(path)]
            self.judge_manifest(arguments, set())
            written = {str(obj(entry)["name"]): entry for entry in as_list(read(path)["entries"])}
        research = {str(entry["name"]): entry for entry in self.committed("research")}
        shipped = {str(entry["name"]): entry for entry in self.committed("deps")}
        self.assertEqual(written, shipped | research)

    def test_legal_review_fields(self) -> None:
        record: Object = {"class": "ios-app-store", "build_digest": "1", "host": "h", "date": "2026-01-02", "passing_checks": ["c"], "reviewer": "r", "items": ["kernel"], "decision": "approved"}
        with tempfile.TemporaryDirectory(prefix="licence-review-") as directory:
            path = pathlib.Path(directory, "support.json")
            for missing in (None, *record):
                with self.subTest(missing=missing):
                    path.write_text(json.dumps({"records": [{key: value for key, value in record.items() if key != missing}]}), encoding="utf-8")
                    self.judge_manifest(["--manifest", str(ROOT / "manifests" / "deps.json"), "--legal-review", str(path)], {"schema"} if missing else set())

    def test_command_line(self) -> None:
        manifest = str(ROOT / "manifests" / "deps.json")
        with tempfile.TemporaryDirectory(prefix="licence-command-") as directory:
            pathlib.Path(directory, "broken.json").write_text("{", encoding="utf-8")
            pathlib.Path(directory, "bundle.json").write_text("{}", encoding="utf-8")
            for arguments, expected in (
                (["--manifest", manifest, "--manifest-only"], (0, "passed")),
                (["--manifest", str(pathlib.Path(directory, "gone.json")), "--manifest-only"], (2, "gone.json: No such file")),
                (["--manifest", str(pathlib.Path(directory, "broken.json")), "--manifest-only"], (2, "is not JSON")),
                (["--manifest", manifest, "--bundle", directory], (2, "lacks the field 'target'")),
                (["--manifest", manifest], (2, "--bundle --manifest-only is required")),
            ):
                with self.subTest(arguments):
                    code, out, err = run(arguments)
                    self.assertEqual((code, out), (expected[0], ""))
                    self.assertIn(expected[1], err)

    def test_expressions(self) -> None:
        for source, shown in (
            ("MIT OR Apache-2.0 AND ISC", "MIT OR (Apache-2.0 AND ISC)"),
            ("(MIT OR Apache-2.0) AND ISC", "(MIT OR Apache-2.0) AND ISC"),
            ("GPL-2.0+ WITH Classpath-exception-2.0", "GPL-2.0-or-later WITH Classpath-exception-2.0"),
        ):
            self.assertEqual(str(checker.parse_expression(source)), shown)
        for source in ("", "MIT OR", "MIT Apache-2.0", "(MIT", "MIT WITH", "AND MIT", "MIT, ISC"):
            with self.subTest(source), self.assertRaises(checker.BadExpression):
                checker.parse_expression(source)

    def test_symbols_are_no_objects(self) -> None:
        # wasm-ld writes the demangled name of a C++ symbol eight columns after an object, and "(anonymous namespace)" gives it the shape of one.
        content = (
            "    Addr      Off     Size Out     In      Symbol\n"
            "       -       20      100         CMakeFiles/app.dir/app.cpp.o:(part::(anonymous namespace)::run())\n"
            "       -       20      100                 part::(anonymous namespace)::run()\n"
            "       -      120       10         /w/libother.a(other.o):(other)\n"
        )
        self.assertEqual(checker.linked_objects(content), {"CMakeFiles/app.dir/app.cpp.o", "/w/libother.a"})

    def test_load_tables(self) -> None:
        self.assertEqual(checker.needed_libraries(elf(3, ["liba.so.1", "libb.so"])), {"liba.so.1", "libb.so"})
        image = portable_executable(["KERNEL32.dll"], ["late.dll"])
        self.assertEqual(checker.needed_libraries(image), {"KERNEL32.dll", "late.dll"})
        self.assertTrue(checker.is_loadable(image))
        # A library that this host's own toolchain builds, with its real load table, dependency file, and linker map.
        compiler = shutil.which("cc")
        assert compiler is not None, "the tests need a C compiler"
        with tempfile.TemporaryDirectory(prefix="licence-cc-") as directory:
            root = pathlib.Path(directory)
            (root / "part one.h").write_text("int part(void);\n", encoding="utf-8")
            (root / "part.c").write_text('#include <stdio.h>\n#include "part one.h"\nint part(void) { return puts("x"); }\n', encoding="utf-8")
            option = "-Wl,-map,part.map" if sys.platform == "darwin" else "-Wl,-Map,part.map"
            subprocess.run([compiler, "-c", "-fPIC", "-MD", "part.c"], cwd=root, check=True)
            subprocess.run([compiler, "-shared", "-o", "libpart.so", "part.o", option], cwd=root, check=True)
            library = (root / "libpart.so").read_bytes()
            self.assertTrue(checker.is_loadable(library))
            self.assertTrue(any(name.startswith(("libc.so", "/usr/lib/libSystem")) for name in checker.needed_libraries(library)))
            opened = checker.depfile_paths((root / "part.d").read_text(encoding="utf-8"))
            self.assertLessEqual({"part.c", "part one.h"}, set(opened))
            self.assertTrue(any(name.endswith("/stdio.h") for name in opened))
            self.assertTrue(any(name.endswith("part.o") for name in checker.linked_objects((root / "part.map").read_text(encoding="utf-8", errors="replace"))))


def as_list(value: Json) -> list[Json]:
    assert isinstance(value, list), value
    return value


PAGE = re.compile(
    r"https://(?:(?:github\.com|gitlab\.com)/[\w.-]+/[\w.-]+|huggingface\.co/(?!datasets/|docs/|api/|spaces/)[\w.-]+/[\w.-]+|(?:crates\.io/(?:api/v1/)?crates|docs\.rs|registry\.npmjs\.org|www\.npmjs\.com/package|www\.nuget\.org/packages)/(?:@[\w.-]+/)?[\w.-]+)"
)


def pages(content: str) -> set[str]:
    """Repository and registry pages in a text, with one form for each registry."""
    found = {match.removesuffix(".git").rstrip(".") for match in PAGE.findall(content)}
    found = {re.sub(r"^https://(?:crates\.io/(?:api/v1/)?crates|docs\.rs)/", "https://crates.io/crates/", page) for page in found}
    return {re.sub(r"^https://(?:registry\.npmjs\.org|www\.npmjs\.com/package)/", "https://www.npmjs.com/package/", page) for page in found}


def package_pages(package: str) -> list[str]:
    kind, _, rest = package.removeprefix("pkg:").partition("/")
    name = rest.rpartition("@")[0] or rest
    prefix = {"cargo": "https://crates.io/crates/", "npm": "https://www.npmjs.com/package/", "huggingface": "https://huggingface.co/", "github": "https://github.com/", "nuget": "https://www.nuget.org/packages/"}.get(kind)
    return [prefix + name.replace("%40", "@")] if prefix else []


if __name__ == "__main__":
    unittest.main()
