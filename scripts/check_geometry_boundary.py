#!/usr/bin/env python3
"""Check that each geometry kernel is bound only by the crate or package that configs/kernel_adapters.json names for it (A-028, A-135), that none of the excluded JavaScript packages is used (A-062), and that no script does the geometry of the project (A-025).

`check_geometry_boundary.py` checks the workspace and the bundle in `dist/pwa/`. `--self-test` proves instead that every tree in `tests/fixtures/boundary/bad/` is refused and every one in `good/` passes. The check prints one line for each test in the form that `scripts/verify_task.py` reads. The self-test prints a line only for a test that fails, because the check follows it in the same suite.

What it refuses in the workspace: a dependency of a crate or a JavaScript package, a vendored library, or a WebAssembly module that does geometry, mesh repair, or the writing of solids and that the configuration does not list, and any mention of a listed one in code outside its owner. Rust code of the workspace may do geometry itself.
"""

from __future__ import annotations

import hashlib
import json
import re
import shutil
import sys
import tempfile
import tomllib
from collections.abc import Iterator
from pathlib import Path

from check_licences import EXCLUDED_TOOL
from check_purity import files, language_rule, make_repository, without_comments

ROOT = Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "tests/fixtures/boundary"
CONFIGURATION = "configs/kernel_adapters.json"
LANGUAGES = "configs/language_boundary.json"

# Words that packages for geometry, mesh repair, or the writing of solids have in their names. A package that has one by chance needs a decision, so it is refused too.
WORDS = (
    "3mf stl step iges brep csg csgrs cad jscad cgal igl libigl geogram occ occt opencascade replicad manifold clipper clipper2 cavalier contour contours "
    "overlay voxel mesh remesh polymesh polygon polyclip polybool earcut earcutr libtess libtess2 delaunator spade triangulate triangulation convex hull "
    "parry truck monstertruck fornjot vtk potrace imagetracer tetgen nurbs offset boolean solid sdf isosurface marching poisson openscad geo geometry"
).split()
GEOMETRY = re.compile(rf"(?:^|[-_/.@])(?:{'|'.join(WORDS)})(?:js|rs|ts|\d+d?)?(?:[-_/.@]|$)", re.IGNORECASE)
# Excluded JavaScript packages, by the names of the licence gate.
EXCLUDED = ("esm-potrace-wasm", "imagetracerjs", "clipper2-ts", "@jscad/3mf-serializer", "@jscad/stl-serializer")
CODE = (".rs", ".js", ".mjs", ".cjs", ".jsx", ".ts", ".mts", ".tsx", ".swift", ".kt", ".java", ".c", ".cc", ".cpp", ".h", ".hpp", ".m", ".mm", ".html")
LOADED = re.compile(r"(?:\bfrom\s*|\bimport\s*\(?\s*|\brequire\s*\(\s*)[\"']([^\"'./][^\"']*)[\"']")
# Tests may load a kernel that they test, and the scripts and manifests have to name what they check.
UNCHECKED = ("tests/", "scripts/", "configs/", "manifests/", "vendor/", "target/", "dist/")
# The kernels that every browser bundle holds. The exact kernel is loaded on demand.
BUNDLED = ("manifold-3d", "clipper2-wasm")

# The exact kernels, each with its owner and what a use of it looks like: a header, a toolkit, or the shim's functions of OCCT, and either package of its browser build.
EXACT = (
    ("OCCT", "crates/occt-adapter", re.compile(r"#include\s*[<\"](?:BRep|Geom|TopoDS|STEPControl|gp_|Standard_)\w*\.hxx|\blib?TK(?:ernel|BRep|DESTEP|Fillet|Mesh)\b|\bp2s_\w+|\bopencascade-sys\b")),
    ("replicad", "packages/brep-worker", re.compile(r"[\"'`]replicad(?:-opencascadejs)?(?:/[^\"'`]*)?[\"'`]")),
)

Adapters = dict[str, dict[str, str | None]]


def toml(path: Path) -> dict[str, dict[str, object]]:
    """A parsed `Cargo.toml`."""
    return tomllib.loads(path.read_text(encoding="utf-8"))


def dependencies(manifest: dict[str, dict[str, object]]) -> Iterator[str]:
    """The packages that a `Cargo.toml` asks for outside its tests, by their real names where it gives them."""
    tables: list[dict[str, object]] = [dict(manifest)]
    tables += [table for table in manifest.get("target", {}).values() if isinstance(table, dict)]
    for table in tables:
        for kind in ("dependencies", "build-dependencies"):
            asked = table.get(kind, {})
            assert isinstance(asked, dict)
            for name, wanted in asked.items():
                yield str(wanted.get("package", name)) if isinstance(wanted, dict) else name


def package_name(loaded: str) -> str:
    """The package of a module that JavaScript loads."""
    return "/".join(loaded.split("/")[: 2 if loaded.startswith("@") else 1])


class Workspace:
    """What the rules need to know of a tree."""

    def __init__(self, root: Path) -> None:
        self.root = root
        self.adapters: Adapters = json.loads((root / CONFIGURATION).read_text(encoding="utf-8"))
        self.modules = {module: owner for owner, entry in self.adapters.items() if (module := entry["browser_module"])}
        # The library through which a package uses its module belongs to that package too.
        self.modules |= {wrapper: owner for owner, entry in self.adapters.items() if (wrapper := entry.get("browser_wrapper"))}
        self.libraries = {library.lower(): owner for owner, entry in self.adapters.items() if (library := entry["native_library"])}
        crates = {path.parent.relative_to(root).as_posix(): toml(path)["package"] for path in root.glob("crates/*/Cargo.toml")}
        self.own = {str(package["name"]) for package in crates.values()}
        # A crate whose list of targets is empty is in no distribution.
        self.unshipped = {folder for folder, package in crates.items() if package.get("metadata") == {"dist": {"targets": []}}}
        table = toml(root / "Cargo.toml").get("workspace", {}).get("dependencies", {}) if (root / "Cargo.toml").is_file() else {}
        assert isinstance(table, dict)
        self.renamed = {name: str(asked["package"]) for name, asked in table.items() if isinstance(asked, dict) and "package" in asked}

    def shipped(self, name: str) -> bool:
        """Whether a file can reach a user."""
        return not name.startswith(UNCHECKED) and not re.match(r"crates/[^/]+/(?:tests|benches|examples)/", name) and "/".join(name.split("/")[:2]) not in self.unshipped

    def cargo(self, name: str, path: Path) -> Iterator[str]:
        """Dependencies of a crate that are not listed, and a library linked outside its owner."""
        manifest = toml(path)
        for package in sorted({self.renamed.get(package, package) for package in dependencies(manifest)} - self.own):
            if GEOMETRY.search(package):
                yield f"{name}: depends on {package}, which is not listed"
        links = str(manifest.get("package", {}).get("links", "")).lower()
        if (links in self.libraries or GEOMETRY.search(links)) and self.libraries.get(links) != name.rpartition("/")[0]:
            yield f"{name}: links {links} without being its owner"

    def npm(self, name: str, path: Path, owner: str | None) -> Iterator[str]:
        """Dependencies of a JavaScript package that are not listed or belong to another owner."""
        manifest = json.loads(path.read_text(encoding="utf-8"))
        for package in sorted({package for kind in ("dependencies", "optionalDependencies", "peerDependencies") for package in manifest.get(kind, {})}):
            wanted = self.modules.get(package)
            if wanted is None and GEOMETRY.search(package):
                yield f"{name}: depends on {package}, which is not listed"
            elif wanted is not None and wanted != owner:
                yield f"{name}: depends on {package}, which belongs to {wanted}"

    def code(self, name: str, path: Path, owner: str | None) -> Iterator[str]:
        """Uses of a kernel in code outside its owner."""
        code = without_comments(path.read_text(encoding="utf-8"), strings=False)
        for module, wanted in self.modules.items():
            if owner != wanted and re.search(rf"(?<![\w-]){re.escape(module)}(?![\w-])", code):
                yield f"{name}: names {module}, which belongs to {wanted}"
        for library, wanted in self.libraries.items():
            if owner != wanted and re.search(rf"\bvendor/{re.escape(library)}\b|\blink\s*\([^)]*\"{re.escape(library)}c?\"|#include\s*[<\"]{re.escape(library)}/", code, re.IGNORECASE):
                yield f"{name}: binds {library}, which belongs to {wanted}"
        if path.suffix != ".rs":
            for package in sorted({package_name(loaded) for loaded in LOADED.findall(code)} - set(self.modules)):
                if GEOMETRY.search(package):
                    yield f"{name}: loads {package}, which is not listed"

    def isolation(self) -> list[str]:
        """Kernels that are not listed, and listed ones outside their owners."""
        found = []
        vendored = {path.name for path in self.root.glob("vendor/*") if path.is_dir()}
        found += [f"vendor/{library}: not listed" for library in sorted(vendored) if library.lower() not in self.libraries]
        for name, path in files(self.root):
            if not self.shipped(name):
                continue
            owner = next((owner for owner in self.adapters if name.startswith(f"{owner}/")), None)
            if path.name == "Cargo.toml":
                found += self.cargo(name, path)
            elif path.name == "package.json":
                found += self.npm(name, path, owner)
            elif path.suffix == ".wasm":
                found.append(f"{name}: a WebAssembly module in the workspace")
            elif path.suffix in CODE:
                found += self.code(name, path, owner)
        return found

    def exact_kernels(self) -> list[str]:
        """Uses of OCCT and of its browser build outside the crate and the package that may bind them. One that no owner has is a fault too, since the rule would then prove nothing."""
        found = []
        for library, owner, pattern in EXACT:
            if owner not in self.adapters:
                found.append(f"{CONFIGURATION}: does not list {owner}")
            used = False
            for name, path in files(self.root):
                if not self.shipped(name) or path.suffix not in (*CODE, ".toml", ".json") or path.name == "package-lock.json":
                    continue
                text = path.read_text(encoding="utf-8")
                code = without_comments(text, strings=False) if path.suffix in CODE else text
                if pattern.search(code):
                    used |= name.startswith(f"{owner}/")
                    if not name.startswith(f"{owner}/"):
                        found.append(f"{name}: uses {library}, which belongs to {owner}")
            if not used:
                found.append(f"{owner}: does not use {library}")
        return found

    def bundle(self, output: Path) -> list[str]:
        """What the browser bundle lacks of the shipped kernels, and WebAssembly modules in it that no one listed."""
        if not (output / "bundle.json").is_file():
            return ["dist/pwa: no bundle was built"]
        entries = {entry["name"]: entry for entry in json.loads((self.root / "manifests/deps.json").read_text(encoding="utf-8"))["entries"]}
        held = {file["path"]: file for file in json.loads((output / "bundle.json").read_text(encoding="utf-8"))["files"]}
        found = [f"{path}: differs from the bundle's listing" for path, file in held.items() if hashlib.sha256((output / path).read_bytes()).hexdigest() != file["sha256"]]
        # A crate of the workspace may be a module too, and `isolation` says which kernels it asks for.
        built = {path for path in held if any(path == f"{name}/{crate.parent.name}/{crate.parent.name.replace('-', '_')}.wasm" for name, entry in entries.items() if entry.get("kind") == "project" for crate in (self.root / entry["source"]).glob("*/Cargo.toml"))}
        found += [f"{path}: a WebAssembly module of no listed kernel" for path, file in held.items() if path.endswith(".wasm") and file["entry"] not in self.modules and path not in built]
        for module in BUNDLED:
            pins = {file["path"]: file["sha256"] for file in entries[module].get("files", [])}
            if not any(path.endswith(".wasm") for path in pins):
                found.append(f"{module}: the manifest pins no WebAssembly module")
            for path, digest in pins.items():
                if held.get(f"{module}/{path}", {}).get("sha256") != digest:
                    found.append(f"{module}: the bundle does not hold the pinned {path}")
        return found

    def excluded(self, output: Path | None) -> list[str]:
        """Excluded packages that the workspace asks for, locks, or loads, or that the bundle holds."""
        named: list[tuple[str, str]] = []
        for name, path in files(self.root):
            if name.startswith("tests/fixtures/"):
                continue
            if path.name in ("package.json", "package-lock.json"):
                document = json.loads(path.read_text(encoding="utf-8"))
                kinds = ("dependencies", "devDependencies", "optionalDependencies", "peerDependencies")
                named += [(name, package) for kind in kinds for package in document.get(kind, {})]
                named += [(name, package.rpartition("node_modules/")[2]) for package in document.get("packages", {})]
            elif path.suffix in CODE and path.suffix != ".rs":
                code = without_comments(path.read_text(encoding="utf-8"), strings=False)
                named += [(name, package_name(loaded)) for loaded in LOADED.findall(code)]
        found = []
        if output is not None:
            if not (output / "bundle.json").is_file():
                return ["dist/pwa: no bundle was built"]
            for file in json.loads((output / "bundle.json").read_text(encoding="utf-8"))["files"]:
                where = f"bundle: {file['path']}"
                named += [(where, part) for part in {file["entry"], *(Path(part).stem for part in Path(file["path"]).parts)}]
                if file["path"].endswith((".js", ".mjs")):
                    text = (output / file["path"]).read_text(encoding="utf-8", errors="replace")
                    found += [f"{where} names {package}, which is excluded" for package in EXCLUDED if package in text]
        for where, package in named:
            found += [f"{where}: {package} is {tool}, which is excluded" for tool in EXCLUDED if EXCLUDED_TOOL[tool].fullmatch(package)]
        return found


    def scripts(self, output: Path | None) -> list[str]:
        """Code outside Rust that could do geometry, repair a mesh, or write a solid (`A-025`): a shipped file in another language outside the directories that may have one, and a script in the bundle that belongs neither to a listed kernel nor to the exact worker, which is the claim's exception."""
        found = language_rule(self.root)
        if output is None:
            return found
        if not (output / "bundle.json").is_file():
            return [*found, "dist/pwa: no bundle was built"]
        for file in json.loads((output / "bundle.json").read_text(encoding="utf-8"))["files"]:
            script = file["path"].endswith((".js", ".mjs", ".cjs"))
            if script and file["entry"] not in self.modules and not file["path"].startswith("photo-to-solid/brep-worker/"):
                found.append(f"bundle: {file['path']} is a script of {file['entry']}, which is no listed kernel")
        return found


def self_test() -> dict[str, list[str]]:
    """The fixture trees that the rules judge wrongly. The name of a tree up to its first dash is the test that it belongs to, and `expected` in a refused one holds what must be said of it."""
    wrong: dict[str, list[str]] = {"kernel_isolation": [], "excluded_packages": [], "exact_kernels": [], "no_script_geometry": []}
    for verdict in ("good", "bad"):
        for case in sorted((FIXTURES / verdict).iterdir()):
            test = case.name.partition("-")[0]
            with tempfile.TemporaryDirectory() as name:
                folder = Path(name)
                shutil.copytree(case, folder, dirs_exist_ok=True, ignore=shutil.ignore_patterns("bundle", "expected"))
                (folder / "configs").mkdir(exist_ok=True)
                shutil.copy(ROOT / CONFIGURATION, folder / CONFIGURATION)
                shutil.copy(ROOT / LANGUAGES, folder / LANGUAGES)
                make_repository(folder)
                # A built bundle is no part of the tree that it was built from, and Git would ignore it under its real name.
                output = case / "bundle" if (case / "bundle").is_dir() else None
                workspace = Workspace(folder)
                if test == "excluded_packages":
                    problems = workspace.excluded(output)
                elif test == "exact_kernels":
                    problems = workspace.exact_kernels()
                elif test == "no_script_geometry":
                    problems = workspace.scripts(output)
                else:
                    problems = [*workspace.isolation(), *(workspace.bundle(output) if output else [])]
            expected = case / "expected"
            wanted = expected.read_text(encoding="utf-8").strip() if expected.is_file() else ""
            if verdict == "good" and problems:
                wrong[test].append(f"good/{case.name}: {problems}")
            if verdict == "bad" and (not wanted or not any(wanted in problem for problem in problems)):
                wrong[test].append(f"bad/{case.name}: not refused for '{wanted}': {problems}")
    return wrong


def report(problems: dict[str, list[str]], quiet: bool) -> int:
    """Print the outcome of each test. The self-test runs before the check that proves the same tests, so it prints a line only for one that fails."""
    for test, found in problems.items():
        for problem in found:
            print(f"  {test}: {problem}")
        if found or not quiet:
            print(f"test boundary::{test} ... {'FAILED' if found else 'ok'}")
    return 1 if any(problems.values()) else 0


def main(arguments: list[str]) -> int:
    if arguments == ["--self-test"]:
        return report(self_test(), quiet=True)
    if arguments:
        print(__doc__, file=sys.stderr)
        return 2
    workspace, output = Workspace(ROOT), ROOT / "dist/pwa"
    return report({"kernel_isolation": [*workspace.isolation(), *workspace.bundle(output)], "excluded_packages": workspace.excluded(output), "exact_kernels": workspace.exact_kernels(), "no_script_geometry": workspace.scripts(output)}, quiet=False)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
