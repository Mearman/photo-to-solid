#!/usr/bin/env python3
"""UK and EU licence gate: judge a provenance manifest and the bundle built from it.

Usage:
    check_licences.py --manifest manifests/deps.json --bundle dist/<target> check_licences.py --manifest manifests/deps.json --manifest-only

Exit status: 0 when nothing breaks a rule, 1 when something does, 2 when the check could not run. Each violation is one line, "<rule>: <subject>: <what is wrong>", where <rule> is the claim of ARCHITECTURE.md that states it, or one of schema, components, precedence, status, undeclared, integrity, declared-licence, and evidence.

A bundle is a directory that holds the shipped files and:

    bundle.json   {"target", "profile", "origin", "slots": {slot: entry}, "files": [{"path", "sha256", "entry", "evidence"}], "fetches": [{"url", "sha256", "entry", "path", "evidence"}]}
                  "origin" is the place that serves the distribution. "evidence" names the directory under evidence/compiled/ and the map under evidence/linked/ of a binary, by default its path. "path" is set on a fetch that brings a file of licences/.
    licences/<entry>/   LICENSE*, COPYRIGHT* unless the licence text holds the notice, NOTICE* where upstream has one, and EXCEPTION* for a weak-copyleft module with one
    evidence/     what the build tools wrote. It is read, not shipped:
        cargo-metadata.json          cargo metadata --format-version 1 --filter-platform <triple>
        chunks.json                  Vite's build manifest
        maps/<file>.map              the source map of each JavaScript file, but for one of a prebuilt module
        compiled/<name>/**/*.d       the dependency files of every compiler run that went into a binary, with each opened file at compiled/<name>/sources/<its path>
        linked/<name>.map            the linker map (GNU ld, lld, ld64, or MSVC)
        fetched/<host>/<path>        what each fetch of code or of a notice brings, by its address
        archives/<sha256>            the pinned sources of a prebuilt library, each downloaded when absent
        cards/<entry>.md             the model card of a weight
        statements/<entry>.txt       a publisher's statement of third-party code
        lockfiles and build manifests under their own names (LOCKFILE_READERS)
"""

from __future__ import annotations

import argparse
import base64
import datetime
import fnmatch
import functools
import hashlib
import html.parser
import io
import json
import os
import pathlib
import re
import struct
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import urllib.parse
import urllib.request
import zipfile
from collections.abc import Callable, Iterable, Iterator
from dataclasses import dataclass, field

ROOT = pathlib.Path(__file__).resolve().parent.parent
SCHEMA = ROOT / "manifests" / "deps.schema.json"
COMPONENTS = ROOT / "tests" / "fixtures" / "licences" / "architecture_components.json"

ALLOWED = frozenset(["MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "BSL-1.0", "ISC", "Zlib", "0BSD", "Unicode-3.0", "CC0-1.0", "Unlicense"])
# A-015: the only exceptions under which GPL code may ship, each for one kind of component.
GPL_PAIRS = {
    "Bison-exception-2.2": ("generated-parser", re.compile(r"GPL-3\.0-or-later")),
    "GCC-exception-3.1": ("compiler-runtime", re.compile(r"GPL-3\.0-or-later")),
    "Linux-syscall-note": ("kernel-headers", re.compile(r"GPL-[123]\.0(-only|-or-later)")),
}
RESEARCH_ONLY = frozenset({"CC-BY-NC-4.0", "CC-BY-NC-SA-4.0"})
CUSTOM_TERMS_KINDS = frozenset({"purchased-grant", "toolchain-runtime", "vendor-library"})
# A-034, user decision D4: the terms of the only toolchain whose runtime objects pass without an irrevocable grant.
REVOCABLE_TOOLCHAIN = "LicenseRef-Microsoft-Visual-Studio"
# A-034, user decision D5: the one library whose terms pass without an irrevocable grant and a right to modify. The terms and the package name it together.
ARCORE_TERMS = "LicenseRef-Google-ARCore"
ARCORE_PACKAGE = "pkg:maven/com.google.ar/core@"
STRONG = re.compile(r"A?GPL-\d")
WEAK = re.compile(r"LGPL-\d")
MPL = "MPL-2.0"
EXACT_KERNEL_SLOT = "exact-kernel"
BUNDLED_NEURAL_RUNTIMES = frozenset({"litert", "openvino"})  # A-129: the other paths are host-provided
REPLACE_METHOD = {
    "pwa": "module-picker",
    "linux": "dynamic-library",
    "windows": "dynamic-library",
    "macos": "dynamic-library",
    "ios": "relink-kit",
    "android": "relink-kit",
}
MOBILE = frozenset({"ios", "android"})
EU_CODES = frozenset(["EU", "EEA", "AT", "BE", "BG", "HR", "CY", "CZ", "DK", "EE", "FI", "FR", "DE", "GR", "HU", "IE", "IT", "LV", "LT", "LU", "MT", "NL", "PL", "PT", "RO", "SK", "SI", "ES", "SE"])
UK_CODES = frozenset({"UK", "GB"})

# A-062, by the names that packages, build manifests, and files give each tool.
EXCLUDED_TOOLS = {
    "esm-potrace-wasm": r"esm-potrace-wasm|potrace",
    "CGAL Alpha Wrapping": r"cgal(-alpha-wrap(ping)?)?|alpha_wrap_3",
    "MeshFix": r"(py)?meshfix",
    "PyMeshLab": r"pymeshlab",
    "PyMaxflow": r"pymaxflow",
    "TetGen": r"tetgen",
    "OpenMVS": r"openmvs",
    "BiNI": r"bini|bilateral_normal_integration",
    "libigl": r"libigl",
    "fTetWild": r"ftetwild|floattetwild",
    "ManifoldPlus": r"manifoldplus",
    "MeshLib": r"meshlib|mrmesh",
    "CadQuery": r"cadquery|cadquery-ocp",
    "casadi": r"casadi",
    "nlopt": r"nlopt",
    "numba": r"numba",
    "trame-vtk": r"trame-vtk",
    "imagetracerjs": r"imagetracerjs",
    "clipper2-ts": r"clipper2-ts",
    "@jscad/3mf-serializer": r"(@jscad/|jscad-)3mf-serializer",
    "@jscad/stl-serializer": r"(@jscad/|jscad-)stl-serializer",
}
EXCLUDED_TOOL = {tool: re.compile(rf"(?:lib)?(?:{names})(?:[-_.]?v?\d[\w.-]*)?", re.IGNORECASE) for tool, names in EXCLUDED_TOOLS.items()}
# A-067, matched anywhere in an entry's name, source, packages, or files, and in fetched addresses.
RESTRICTED_CHECKPOINTS = {
    "Hunyuan3D": re.compile(r"hunyuan-?3d", re.IGNORECASE),
    "FlashVDM": re.compile(r"flash-?vdm", re.IGNORECASE),
    "TripoSG": re.compile(r"triposg", re.IGNORECASE),
    "Llama 3.2 Vision": re.compile(r"llama[-_ ]?3[._]2[-_ ]?(\d+b[-_ ]?)?vision", re.IGNORECASE),
    "UltraShape 1.0": re.compile(r"ultrashape", re.IGNORECASE),
    "Spe3DUp": re.compile(r"spe3dup", re.IGNORECASE),
    "Pixal3D": re.compile(r"pixal3d", re.IGNORECASE),
}

Table = dict[str, object]


class CannotCheck(Exception):
    """The check could not run, which is neither a pass nor a violation."""


# Reading JSON whose shape the schema has established.


def table(value: object) -> Table:
    if not isinstance(value, dict):
        raise CannotCheck(f"expected an object, found {value!r:.80}")
    return value


def items(value: object) -> list[object]:
    if not isinstance(value, list):
        raise CannotCheck(f"expected a list, found {value!r:.80}")
    return value


def text(value: object) -> str:
    if not isinstance(value, str):
        raise CannotCheck(f"expected a string, found {value!r:.80}")
    return value


def tables(value: object) -> list[Table]:
    return [table(item) for item in items(value)]


def texts(value: object) -> list[str]:
    return [text(item) for item in items(value)]


def load_json(path: pathlib.Path) -> object:
    try:
        value: object = json.loads(path.read_text(encoding="utf-8"))
    except OSError as error:
        raise CannotCheck(f"{path}: {error.strerror}") from error
    except ValueError as error:
        raise CannotCheck(f"{path} is not JSON: {error}") from error
    return value


# The part of JSON Schema that deps.schema.json uses.

JSON_TYPES: dict[str, type] = {"object": dict, "array": list, "string": str, "boolean": bool, "integer": int}
ANNOTATIONS = frozenset({"$schema", "$defs", "title", "description"})


def schema_errors(value: object, schema: Table, root: Table, where: str) -> Iterator[str]:
    """Yield every way in which value breaks schema. An unsupported keyword is an error of the schema, not a pass."""
    for keyword, rule in schema.items():
        if keyword in ANNOTATIONS:
            continue
        if keyword == "$ref":
            target = table(table(root["$defs"])[text(rule).removeprefix("#/$defs/")])
            yield from schema_errors(value, target, root, where)
        elif keyword == "type":
            if not isinstance(value, JSON_TYPES[text(rule)]) or (isinstance(value, bool) and rule != "boolean"):
                yield f"{where}: not of type {rule}"
                return
        elif keyword == "const":
            if value != rule:
                yield f"{where}: must be {rule!r}"
        elif keyword == "enum":
            if value not in items(rule):
                yield f"{where}: {value!r} is not one of {rule}"
        elif keyword == "pattern":
            if isinstance(value, str) and not re.search(text(rule), value):
                yield f"{where}: {value!r} does not match {rule}"
        elif keyword == "minLength":
            if isinstance(value, str) and isinstance(rule, int) and len(value) < rule:
                yield f"{where}: is empty"
        elif keyword == "minItems":
            if isinstance(value, list) and isinstance(rule, int) and len(value) < rule:
                yield f"{where}: has too few items"
        elif keyword == "items":
            if isinstance(value, list):
                for index, item in enumerate(value):
                    yield from schema_errors(item, table(rule), root, f"{where}[{index}]")
        elif keyword == "required":
            if isinstance(value, dict):
                for key in texts(rule):
                    if key not in value:
                        yield f"{where}: lacks the required field {key}"
        elif keyword == "properties":
            if isinstance(value, dict):
                for key, sub in table(rule).items():
                    if key in value:
                        yield from schema_errors(value[key], table(sub), root, f"{where}.{key}")
        elif keyword == "additionalProperties":
            if isinstance(value, dict):
                for key in value.keys() - table(schema.get("properties", {})).keys():
                    if rule is False:
                        yield f"{where}: has the unknown field {key}"
                    else:
                        yield from schema_errors(value[key], table(rule), root, f"{where}.{key}")
        elif keyword == "anyOf":
            if all(any(True for _ in schema_errors(value, option, root, where)) for option in tables(rule)):
                yield f"{where}: fits none of the allowed forms"
        else:
            raise CannotCheck(f"deps.schema.json uses the unsupported keyword {keyword}")


# SPDX licence expressions.


@dataclass(frozen=True)
class Licence:
    """One licence of an expression, with its exception where it has one."""

    identifier: str
    exception: str | None = None

    def __str__(self) -> str:
        return f"{self.identifier} WITH {self.exception}" if self.exception else self.identifier


@dataclass(frozen=True)
class Compound:
    """An AND or OR of two or more expressions."""

    operator: str
    operands: tuple[Expression, ...]

    def __str__(self) -> str:
        parts = [f"({part})" if isinstance(part, Compound) else str(part) for part in self.operands]
        return f" {self.operator} ".join(parts)


Expression = Licence | Compound


class BadExpression(ValueError):
    """A licence field that is not an SPDX expression."""


@functools.cache
def parse_expression(source: str) -> Expression:
    """Parse an SPDX expression, in which AND binds more tightly than OR. Raises BadExpression."""
    tokens = re.findall(r"[()]|[^\s()]+", source)

    def fail() -> BadExpression:
        return BadExpression(f"{source!r} is not an SPDX expression")

    def chain(operator: str, operand: Callable[[], Expression]) -> Expression:
        parts = [operand()]
        while tokens and tokens[0] == operator:
            tokens.pop(0)
            parts.append(operand())
        return parts[0] if len(parts) == 1 else Compound(operator, tuple(parts))

    def disjunction() -> Expression:
        return chain("OR", lambda: chain("AND", single))

    def single() -> Expression:
        if not tokens:
            raise fail()
        token = tokens.pop(0)
        if token == "(":
            inner = disjunction()
            if not tokens or tokens.pop(0) != ")":
                raise fail()
            return inner
        if not re.fullmatch(r"[A-Za-z0-9.-]+\+?", token) or token in {"AND", "OR", "WITH"}:
            raise fail()
        identifier = token[:-1] + "-or-later" if token.endswith("+") else token
        if tokens and tokens[0] == "WITH":
            tokens.pop(0)
            if not tokens or not re.fullmatch(r"[A-Za-z0-9.-]+", tokens[0]):
                raise fail()
            return Licence(identifier, tokens.pop(0))
        return Licence(identifier)

    result = disjunction()
    if tokens:
        raise fail()
    return result


def leaves(expression: Expression) -> Iterator[Licence]:
    if isinstance(expression, Licence):
        yield expression
    else:
        for operand in expression.operands:
            yield from leaves(operand)


def canonical(source: str) -> str:
    """A form of a licence field in which operand order, SPDX's old GNU names, and Cargo's old slash do not matter."""

    def order(expression: Expression) -> str:
        if isinstance(expression, Licence):
            name = re.sub(r"^([AL]?GPL-\d\.\d)$", r"\1-only", expression.identifier)
            return str(Licence(name, expression.exception))
        return "(" + f" {expression.operator} ".join(sorted(order(operand) for operand in expression.operands)) + ")"

    return order(parse_expression(source.replace("/", " OR ")))


# What a text says about its own licence.

FAMILIES = {
    family: re.compile(pattern, re.IGNORECASE | re.MULTILINE)
    for family, pattern in {
        "AGPL": r"^\W*GNU AFFERO GENERAL PUBLIC LICENSE\b|under the terms of (?:version \d+ of )?the\s+GNU\s+Affero\s+General\s+Public",
        "LGPL": r"^\W*GNU (?:LESSER|LIBRARY) GENERAL PUBLIC LICENSE\b|under the terms of (?:version \d+(?:\.\d+)? of )?the\s+GNU\s+(?:Lesser|Library)\s+General\s+Public",
        "GPL": r"^\W*GNU GENERAL PUBLIC LICENSE\b|under the terms of (?:version \d+ of )?the\s+GNU\s+General\s+Public",
        "MPL": r"Mozilla\s+Public\s+License|\bMPL[- ]?2\.0\b",
        "NC": r"\bCC[- ]BY[- ]NC\b|Attribution-NonCommercial|non-?commercial\s+(?:research\s+)?(?:use|purposes)\s+only|(?:only|solely)\s+for\s+non-?commercial\b(?!\s+distribution)",
    }.items()
}
FAMILY_RULE = {"AGPL": "A-015", "GPL": "A-015", "LGPL": "A-016", "MPL": "A-098", "NC": "A-034"}
SPDX_TAG = re.compile(r"SPDX-License-Identifier:[ \t]*([^\r\n*]+?)[ \t]*(?:\*/|-->|\r|\n|$)")
EU_OR_UK = r"(?:European\s+Union|\bE\.?U\.?\b|European\s+Economic\s+Area|\bEEA\b|United\s+Kingdom|\bU\.?K\.?\b|Great\s+Britain)"
EXCLUDING = (
    r"(?:(?:does|do|shall)\s+not\s+apply\s+(?:in|to)|exclud(?:es|ing)|other\s+than|except\s+(?:in|for)|outside(?:\s+of)?"
    r"|not\s+(?:being\s+)?(?:granted|licensed|permitted|available|authori[sz]ed|offered|distributed)"
    r"|may\s+not\s+(?:be\s+)?(?:use|used|distribute|distributed))"
)
TERRITORY = re.compile(
    rf"{EXCLUDING}[^.;]{{0,240}}?{EU_OR_UK}|{EU_OR_UK}[^.;]{{0,80}}?\b(?:is|are)\s+(?:excluded|not\s+(?:permitted|licensed|authori[sz]ed))"
    r"|extra_gated_eu_disallowed:\s*true",
    re.IGNORECASE,
)


def family_of(identifier: str) -> str:
    return "NC" if "-NC" in identifier else re.split(r"-\d", identifier)[0]


# Dynamic libraries that a binary asks the loader for.


def binary_format(data: bytes) -> str | None:
    if data[:4] == b"\x7fELF":
        return "elf"
    if data[:4] == b"\0asm":
        return "wasm"
    if data[:4] in (b"\xcf\xfa\xed\xfe", b"\xce\xfa\xed\xfe", b"\xca\xfe\xba\xbe"):
        return "mach-o"
    if data[:2] == b"MZ":
        return "pe"
    if data[:8] == b"!<arch>\n":
        return "archive"
    return None


def needed_libraries(data: bytes) -> set[str]:
    """Names in the load table of an ELF, Mach-O, or PE file. Raises CannotCheck when the table cannot be read."""
    reader = {"elf": _elf_needed, "mach-o": _mach_o_needed, "pe": _pe_needed}.get(binary_format(data) or "")
    if reader is None:
        return set()
    try:
        return reader(data)
    except (struct.error, ValueError, IndexError, StopIteration) as error:
        raise CannotCheck(f"unreadable load table: {error!r}") from error


def _number(form: str, data: bytes, offset: int) -> int:
    value: int = struct.unpack_from(form, data, offset)[0]
    return value


def _c_string(data: bytes, offset: int) -> str:
    return data[offset : data.index(b"\0", offset)].decode("utf-8", "surrogateescape")


def _elf_needed(data: bytes) -> set[str]:
    wide, order = data[4] == 2, "<" if data[5] == 1 else ">"
    table_at = _number(order + ("Q" if wide else "I"), data, 32 if wide else 28)
    size, count = struct.unpack_from(order + "HH", data, 54 if wide else 42)
    segments: list[tuple[int, int, int, int]] = []
    for index in range(count):
        at = table_at + index * size
        if wide:
            kind, _, offset, address, _, length = struct.unpack_from(order + "IIQQQQ", data, at)
        else:
            kind, offset, address, _, length = struct.unpack_from(order + "IIIII", data, at)
        segments.append((kind, offset, address, length))
    pair = order + ("qQ" if wide else "iI")
    step = struct.calcsize(pair)
    entries: list[tuple[int, int]] = []
    for kind, offset, _, length in segments:
        if kind == 2:  # PT_DYNAMIC
            entries += [struct.unpack_from(pair, data, offset + at) for at in range(0, length - step + 1, step)]
    strings = next((value for tag, value in entries if tag == 5), None)  # DT_STRTAB
    if strings is None:
        return set()
    base = next(offset + strings - address for kind, offset, address, length in segments if kind == 1 and address <= strings < address + length)
    return {_c_string(data, base + value) for tag, value in entries if tag == 1}  # DT_NEEDED


def _mach_o_needed(data: bytes) -> set[str]:
    if data[:4] == b"\xca\xfe\xba\xbe":  # one image for each architecture
        images = [struct.unpack_from(">II", data, 16 + index * 20) for index in range(_number(">I", data, 4))]
        return {name for offset, size in images for name in _mach_o_needed(data[offset : offset + size])}
    at = 32 if data[0] == 0xCF else 28
    names: set[str] = set()
    for _ in range(_number("<I", data, 16)):
        command, size = struct.unpack_from("<II", data, at)
        if command in (0xC, 0x80000018, 0x8000001F, 0x80000023, 0x20):  # load, weak, re-export, upward, lazy
            names.add(_c_string(data, at + _number("<I", data, at + 8)))
        at += size
    return names


def _pe_needed(data: bytes) -> set[str]:
    header = _number("<I", data, 60)
    if data[header : header + 4] != b"PE\0\0":
        raise ValueError("no PE signature")
    optional = header + 24
    directories = optional + (112 if _number("<H", data, optional) == 0x20B else 96)
    sections = optional + _number("<H", data, header + 20)
    spans = [struct.unpack_from("<IIII", data, sections + index * 40 + 8) for index in range(_number("<H", data, header + 6))]

    def at(address: int) -> int:
        for size, virtual, raw_size, raw in spans:
            if virtual <= address < virtual + max(size, raw_size):
                place: int = raw + address - virtual
                return place
        raise ValueError("an address outside every section")

    names: set[str] = set()
    # Directory 1 is the import table and 13 the delay-load table. The place of the name and the record size differ.
    for directory, name_at, record in ((1, 12, 20), (13, 4, 32)):
        address = _number("<I", data, directories + directory * 8)
        row = at(address) if address else None
        while row is not None and (name := _number("<I", data, row + name_at)):
            names.add(_c_string(data, at(name)))
            row += record
    return names


def is_loadable(data: bytes) -> bool:
    """Whether a binary is a dynamic library."""
    kind = binary_format(data)
    if kind == "elf":
        return _number("<H" if data[5] == 1 else ">H", data, 16) == 3  # ET_DYN
    if kind == "mach-o":
        image = data[_number(">I", data, 16) :] if data[:4] == b"\xca\xfe\xba\xbe" else data
        return _number("<I", image, 12) in (6, 8)  # MH_DYLIB, MH_BUNDLE
    if kind == "pe":
        return bool(_number("<H", data, _number("<I", data, 60) + 22) & 0x2000)  # IMAGE_FILE_DLL
    return False


DEX = b"dex\n"
# What D8 adds to the name of the class for which it makes another.
MADE_BY_D8 = re.compile(r"(?:-IA|\$-CC|-\$\$\w+|\$\$(?:External|Internal)Synthetic\w+)$")
# What a packaged application holds beside its code: its manifest and the resources of its libraries.
# The file in which an application finds the licence texts that it shows.
LICENCE_LIST = "licences.json"
PACKED_DATA = re.compile(r"AndroidManifest\.xml|resources\.arsc|res/.+|[\w.-]+\.app/Info\.plist")


def dex_classes(data: bytes) -> set[str]:
    """The names of the classes that a file of Android bytecode defines, with slashes."""
    if data[4:8] not in (b"035\0", b"037\0", b"038\0", b"039\0", b"040\0"):
        raise CannotCheck(f"bytecode of the unknown version {data[4:7]!r}")
    strings, types, (count, classes) = _number("<I", data, 0x3C), _number("<I", data, 0x44), struct.unpack_from("<II", data, 0x60)
    found = set()
    for index in range(count):
        described = _number("<I", data, types + 4 * _number("<I", data, classes + 32 * index))
        start = _number("<I", data, strings + 4 * described)
        # The text follows its length, which is a number of seven bits a byte.
        while data[start] & 0x80:
            start += 1
        found.add(_c_string(data, start + 1).removeprefix("L").removesuffix(";"))
    return found


def is_library_name(name: str) -> bool:
    return re.search(r"\.(so(\.[\d.]+)?|dylib|tbd|dll)$", name, re.IGNORECASE) is not None


# Files that build tools write.


def depfile_paths(content: str) -> list[str]:
    """Files named as prerequisites in a make-style dependency file."""
    found: list[str] = []
    for line in re.sub(r"\\\r?\n", " ", content).splitlines():
        # The colon that ends the target is followed by a space or the end, unlike that of a Windows drive.
        _, separator, prerequisites = re.sub(r":(?=\s|$)", "\0", line, count=1).partition("\0")
        if separator and not line.startswith("#"):
            found += [re.sub(r"\\([ #])", r"\1", part).replace("$$", "$") for part in re.findall(r"(?:\\[ #]|\S)+", prerequisites)]
    return found


MAP_READERS = (
    # GNU ld: "LOAD path"
    (re.compile(r"^Linker script and memory map", re.MULTILINE), re.compile(r"^LOAD (\S.*)$", re.MULTILINE)),
    # ld64: "[  1] path"
    (re.compile(r"^# Object files:", re.MULTILINE), re.compile(r"^\[\s*\d+\] (\S.*)$", re.MULTILINE)),
    # lld and wasm-ld: the input column is "path:(section)". A symbol stands eight spaces further to the right, and a C++ one can hold ":(" too. The numbers are taken without a way back, or the last of them would count as the start of such a symbol.
    (re.compile(r"^\s*(?:VMA|Addr)\s.*\bIn\b", re.MULTILINE), re.compile(r"^\s*(?:-|[0-9a-f]+)(?:\s+[0-9a-f]+(?=\s)){2,3}+ {1,9}(\S.*?):\(", re.MULTILINE)),
    # MSVC: the last column is "library:object"
    (re.compile(r"Publics by Value", re.MULTILINE), re.compile(r"^\s*[0-9a-f]{4}:[0-9a-f]{8}\s+\S+\s+[0-9a-f]{8,16}\s+(?:f\s+)?(?:i\s+)?(\S+)\s*$", re.MULTILINE | re.IGNORECASE)),
)


def linked_objects(content: str) -> set[str]:
    """Objects and archives that a linker map lists, without archive members. Empty for a map of an unknown linker."""
    for heading, row in MAP_READERS:
        if heading.search(content):
            names = {re.sub(r"[(\[][^()\[\]]*[)\]]$", "", name.strip()) for name in row.findall(content)}
            return {name for name in names if name != "linker synthesized" and not name.startswith("<")}
    return set()


def npm_url(name: str, version: str) -> str:
    return f"pkg:npm/{name.replace('@', '%40')}@{version}"


def python_url(name: str, version: str) -> str:
    return f"pkg:pypi/{re.sub(r'[-_.]+', '-', name).lower()}@{version}"


def repository(address: str) -> str:
    return re.sub(r"^(https?://|git@)|\.git$", "", address).replace(":", "/").lower()


def read_cargo_lock(content: str) -> Iterator[str]:
    for package in tables(tomllib.loads(content).get("package", [])):
        if "source" in package:  # a package without one is a member of the workspace
            yield f"pkg:cargo/{package['name']}@{package['version']}"


def npm_packages(content: str) -> Iterator[tuple[str, object]]:
    """Each package of a package-lock.json, with the licence that it states or None."""
    lock = table(json.loads(content))
    if lock.get("lockfileVersion") not in (2, 3):
        raise ValueError("package-lock.json is not of version 2 or 3")
    for path, value in table(lock["packages"]).items():
        package = table(value)
        if "node_modules/" in path and not package.get("link"):
            name = text(package.get("name", path.rpartition("node_modules/")[2]))
            yield npm_url(name, text(package["version"])), package.get("license")


def read_npm_lock(content: str) -> Iterator[str]:
    return (package for package, _ in npm_packages(content))


def read_package_resolved(content: str) -> Iterator[str]:
    resolved = table(json.loads(content))
    for pin in tables(resolved["pins"] if "pins" in resolved else table(resolved["object"])["pins"]):
        state = table(pin["state"])
        yield f"pkg:swift/{repository(text(pin.get('location', pin.get('repositoryURL'))))}@{state.get('version') or state['revision']}"


def read_gradle_lock(content: str) -> Iterator[str]:
    for line in content.splitlines():
        if line.strip() and not line.startswith(("#", "empty=")):
            group, artefact, version = line.partition("=")[0].split(":")
            yield f"pkg:maven/{group}/{artefact}@{version}"


def read_uv_lock(content: str) -> Iterator[str]:
    for package in tables(tomllib.loads(content).get("package", [])):
        if not table(package.get("source", {})).keys() & {"virtual", "editable"}:
            yield python_url(text(package["name"]), text(package["version"]))


def read_requirements(content: str) -> Iterator[str]:
    for line in re.sub(r"\\\r?\n", " ", content).splitlines():
        if requirement := re.sub(r"(^|\s)#.*", "", line).strip():
            match = re.match(r"([A-Za-z0-9._-]+)(?:\[[^\]]*\])?\s*==\s*([^\s;]+)", requirement)
            if match is None:
                raise ValueError(f"not a pinned requirement: {requirement}")
            yield python_url(match[1], match[2])


def read_vcpkg(content: str) -> Iterator[str]:
    manifest = table(json.loads(content))
    pinned = {text(item["name"]): text(item["version"]) for item in tables(manifest.get("overrides", []))}
    for item in items(manifest.get("dependencies", [])):
        name = item if isinstance(item, str) else text(table(item)["name"])
        if name not in pinned:
            raise ValueError(f"{name} has no version under overrides")
        yield f"pkg:vcpkg/{name}@{pinned[name]}"


def read_conan_lock(content: str) -> Iterator[str]:
    lock = table(json.loads(content))
    for section in ("requires", "build_requires", "python_requires"):
        for reference in texts(lock.get(section, [])):
            yield "pkg:conan/" + re.split(r"[#%@]", reference)[0].replace("/", "@")


def read_gitmodules(content: str) -> Iterator[str]:
    for address in re.findall(r"^\s*url\s*=\s*(\S+)", content, re.MULTILINE):
        yield f"pkg:generic/{repository(address)}"


def read_cmake_cache(content: str) -> Iterator[str]:
    """CMake caches "<project>_SOURCE_DIR" for every project() that the build configured, subprojects included."""
    top = re.search(r"^CMAKE_PROJECT_NAME:STATIC=(.*)$", content, re.MULTILINE)
    if top is None:
        raise ValueError("no CMAKE_PROJECT_NAME")
    for name in re.findall(r"^(\w[\w.+-]*)_SOURCE_DIR:STATIC=", content, re.MULTILINE):
        if name != top[1]:
            yield f"pkg:cmake/{name.lower()}"


LOCKFILE_READERS: dict[str, Callable[[str], Iterator[str]]] = {
    "Cargo.lock": read_cargo_lock,
    "package-lock.json": read_npm_lock,
    "Package.resolved": read_package_resolved,
    "gradle.lockfile": read_gradle_lock,
    "buildscript-gradle.lockfile": read_gradle_lock,
    "uv.lock": read_uv_lock,
    "requirements.txt": read_requirements,
    "vcpkg.json": read_vcpkg,
    "conan.lock": read_conan_lock,
    ".gitmodules": read_gitmodules,
    "CMakeCache.txt": read_cmake_cache,
}

HUB_LICENCES = {identifier.lower(): identifier for identifier in (*ALLOWED, *RESEARCH_ONLY, MPL)} | {
    "gpl-2.0": "GPL-2.0-only",
    "gpl-3.0": "GPL-3.0-only",
    "agpl-3.0": "AGPL-3.0-only",
}


def front_matter(card: str) -> dict[str, list[str]]:
    """The top-level keys of a model card's metadata, with scalars as one-item lists. Nested values are left out."""
    match = re.match(r"---\r?\n(.*?)\r?\n---", card, re.DOTALL)
    found: dict[str, list[str]] = {}
    key = ""
    for line in match[1].splitlines() if match else []:
        if top := re.match(r"([A-Za-z0-9_-]+):\s*(.*)$", line):
            key, value = top[1], top[2].strip()
            inline = value[1:-1].split(",") if value.startswith("[") else [value]
            found[key] = [part.strip().strip("'\"") for part in inline if part.strip()]
        elif item := re.match(r"\s*-\s+([^:]+)$", line):
            found.setdefault(key, []).append(item[1].strip().strip("'\""))
    return found


class PageLinks(html.parser.HTMLParser):
    """Collects what a page loads at the start, and its subresource-integrity attributes."""

    def __init__(self) -> None:
        super().__init__()
        self.loads: list[str] = []
        self.integrity: list[tuple[str, str]] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        values = {name: value or "" for name, value in attrs}
        address = values.get("src") if tag == "script" else values.get("href") if tag == "link" else None
        if not address:
            return
        if tag == "script" or set(values.get("rel", "").split()) & {"preload", "modulepreload", "prefetch", "stylesheet"}:
            self.loads.append(address)
        if "integrity" in values:
            self.integrity.append((address, values["integrity"]))


# Judging entries.


@dataclass
class Report:
    violations: list[tuple[str, str, str]] = field(default_factory=list)

    def add(self, rule: str, subject: str, message: str) -> None:
        violation = (rule, subject, " ".join(message.split()))
        if violation not in self.violations:
            self.violations.append(violation)


def ancestor_names(value: object) -> list[str]:
    return texts(value) if isinstance(value, list) else []


def package_name(package: str) -> str:
    """The name in a package URL, without type, namespace, or version. An npm scope is part of the name."""
    kind, _, rest = package.removeprefix("pkg:").partition("/")
    path = urllib.parse.unquote(rest.rpartition("@")[0] or rest)
    return path if kind == "npm" else path.rpartition("/")[2]


def excluded_tool(label: str) -> str | None:
    return next((tool for tool, pattern in EXCLUDED_TOOL.items() if pattern.fullmatch(label)), None)


@dataclass
class Gate:
    """The licence rules over one set of entries, for one profile."""

    entries: dict[str, Table]
    research: bool
    report: Report

    def shipped(self, target: str | None = None) -> list[Table]:
        return [entry for entry in self.entries.values() if entry["status"] == "shipped" and (target is None or target in items(entry["targets"]))]

    def judge_all(self) -> None:
        for entry in self.entries.values():
            self.judge_fields(entry)
            if entry["kind"] == "weight":
                self.judge_lineage_fields(entry)
        for entry in self.shipped():
            self.judge_shipped(entry)

    def judge_fields(self, entry: Table) -> None:
        """Fields whose need depends on the kind or status, which the schema does not express."""
        name = text(entry["name"])
        needed = [] if entry["kind"] == "project" else ["licence", "clearance"]
        needed += {"recorded": ["reason"], "shipped": ["delivery"]}.get(text(entry["status"]), [])
        for key in needed:
            if key not in entry:
                self.report.add("schema", name, f"lacks the required field {key}")
        if entry["status"] != "recorded" and "reason" in entry:
            self.report.add("schema", name, "gives a reason for exclusion although it is not recorded")
        clearance = table(entry.get("clearance", {}))
        if clearance and "commercial" not in clearance and entry["kind"] != "dataset":
            self.report.add("A-034", name, "has no commercial verdict")
        for key in ("territory", "commercial"):
            verdict = table(clearance.get(key, {"verdict": "cleared"}))
            if verdict["verdict"] != "cleared" and "term" not in verdict:
                self.report.add("schema", name, f"does not state the term behind its {key} verdict")
        for terms in tables(clearance.get("terms", [])):
            try:
                datetime.date.fromisoformat(text(terms["retrieved"]))
            except ValueError:
                self.report.add("schema", name, f"{terms['retrieved']} is not a date")

    def judge_shipped(self, entry: Table) -> None:
        name = text(entry["name"])
        self.judge_names(entry)
        if entry["kind"] == "project":
            return
        if entry["kind"] == "platform":
            self.report.add("A-034", name, "a component of the platform is host-provided and cannot be shipped")
        if "licence" in entry:
            self.judge_licence(entry)
        self.judge_territory(entry, name)
        self.judge_commercial(entry, name)
        if entry["kind"] == "weight":
            self.judge_ancestry(entry)

    def judge_names(self, entry: Table) -> None:
        name, packages = text(entry["name"]), texts(entry.get("packages", []))
        for tool in sorted({found for label in (name, *map(package_name, packages)) if (found := excluded_tool(label))}):
            self.report.add("A-062", name, f"{tool} is an excluded tool")
        labels = " ".join([name, text(entry["source"]), *packages, *(text(file["path"]) for file in tables(entry.get("files", [])))])
        for checkpoint, pattern in RESTRICTED_CHECKPOINTS.items():
            if pattern.search(labels):
                self.report.add("A-067", name, f"{checkpoint} is a territory-restricted checkpoint")

    def judge_licence(self, entry: Table) -> None:
        name, stated = text(entry["name"]), texts(entry.get("conflicting_licences", []))
        if stated and not self.conflict_allowed(entry):
            self.report.add("A-034", name, f"its publisher's licence statements conflict: {', '.join(stated)}")
        self.judge_expression(entry, text(entry["licence"]), texts(entry.get("elected", [])), name)

    def conflict_allowed(self, entry: Table) -> bool:
        """Whether the research profile allows every one of a weight's conflicting licences."""
        stated = texts(entry.get("conflicting_licences", []))
        return self.research and entry["kind"] == "weight" and bool(stated) and all(licence in ALLOWED | RESEARCH_ONLY for licence in stated)

    def judge_expression(self, entry: Table, source: str, elected: list[str], subject: str) -> None:
        try:
            expression = parse_expression(source)
            choices = {str(parse_expression(choice)) for choice in elected}
        except BadExpression as error:
            self.report.add("A-015", subject, str(error))
            return
        self.judge_part(entry, expression, choices, subject)

    def judge_part(self, entry: Table, expression: Expression, elected: set[str], subject: str) -> None:
        if isinstance(expression, Licence):
            if found := self.licence_problem(entry, expression):
                self.report.add(found[0], subject, found[1])
            return
        chosen = expression.operands
        if expression.operator == "OR":
            chosen = tuple(operand for operand in chosen if str(operand) in elected)
            if not chosen:
                self.report.add("A-015", subject, f"no operand of {expression} is recorded as elected")
        for operand in chosen:
            self.judge_part(entry, operand, elected, subject)

    def licence_problem(self, entry: Table, licence: Licence) -> tuple[str, str] | None:
        """Why the entry may not be shipped under this licence, as (rule, message), or None."""
        kind, identifier = text(entry["kind"]), licence.identifier
        if STRONG.match(identifier):
            pair = GPL_PAIRS.get(licence.exception or "")
            allowed = pair is not None and pair[0] == kind and pair[1].fullmatch(identifier)
            return None if allowed else ("A-015", f"{licence} is strong copyleft")
        if identifier == MPL:
            return "A-098", f"{MPL} is banned from every build"
        if WEAK.match(identifier):
            return None if "module" in entry else ("A-016", f"{licence} is weak copyleft, and the entry is no replaceable module")
        if identifier == ARCORE_TERMS:
            return None if is_arcore(entry) else ("A-015", f"{identifier} covers com.google.ar:core only")
        if identifier.startswith("LicenseRef-"):
            return None if kind in CUSTOM_TERMS_KINDS else ("A-015", f"{identifier} is outside the allowlist")
        if identifier in RESEARCH_ONLY:
            return None if self.research and kind == "weight" else ("A-153", f"{identifier} is allowed for the weights of a research build only")
        return None if identifier in ALLOWED else ("A-015", f"{identifier} is outside the allowlist")

    def judge_territory(self, entry: Table, subject: str) -> None:
        clearance, name = table(entry.get("clearance", {})), text(entry["name"])
        territory = table(clearance.get("territory", {"verdict": "unknown"}))
        if not items(clearance.get("terms", [])):
            self.report.add("A-014", subject, f"{name} has no pinned terms")
        if territory["verdict"] != "cleared":
            self.report.add("A-014", subject, f"the territory verdict of {name} is {territory['verdict']}")
        for key, what in (("excludes", "use"), ("excludes_outputs", "use of outputs or derivatives")):
            for code in texts(territory.get(key, [])):
                if code.upper() in EU_CODES | UK_CODES:
                    self.report.add("A-014", subject, f"{name} excludes {what} in {code}")

    def judge_commercial(self, entry: Table, subject: str) -> None:
        if self.research and entry["kind"] == "weight" and (entry.get("licence") in RESEARCH_ONLY or self.conflict_allowed(entry)):
            return
        name = text(entry["name"])
        commercial = table(table(entry.get("clearance", {})).get("commercial", {"verdict": "unknown"}))
        if commercial["verdict"] != "cleared":
            self.report.add("A-034", subject, f"the commercial verdict of {name} is {commercial['verdict']}")
        if "grant" not in commercial:
            self.report.add("A-034", subject, f"{name} records no grant")
            return
        grant = table(commercial["grant"])
        needed = ["commercial_use", "output_use", "redistribution", "worldwide"]
        if (entry["kind"], entry.get("licence")) != ("toolchain-runtime", REVOCABLE_TOOLCHAIN):
            needed.append("irrevocable")
        if is_arcore(entry):
            needed.remove("irrevocable")
        elif entry["kind"] not in {"purchased-grant", "toolchain-runtime"}:
            needed.append("modification")
        for term in needed:
            if grant[term] is not True:
                self.report.add("A-034", subject, f"the terms of {name} do not grant {term.replace('_', ' ')}")
        for cap in texts(grant["caps"]):
            self.report.add("A-034", subject, f"the terms of {name} are capped: {cap}")
        if entry["kind"] == "vendor-library" and entry.get("loaded_by") not in BUNDLED_NEURAL_RUNTIMES:
            self.report.add("A-034", subject, "vendor-library terms cover only a library that a bundled neural runtime loads")

    def judge_lineage_fields(self, entry: Table) -> None:
        name, lineage = text(entry["name"]), table(entry.get("lineage", {}))
        # The generator of an untrained synthetic weight stands in place of a dataset.
        for key, kinds in (("bases", {"weight"}), ("teachers", {"weight"}), ("datasets", {"dataset", "tool", "project"})):
            if key not in lineage:
                self.report.add("A-096", name, f"does not state its {key}")
            for ancestor in ancestor_names(lineage.get(key)):
                if ancestor not in self.entries:
                    self.report.add("A-096", name, f"{ancestor}, of its {key}, has no entry")
                elif self.entries[ancestor]["kind"] not in kinds:
                    self.report.add("A-096", name, f"{ancestor}, of its {key}, is of kind {self.entries[ancestor]['kind']}")

    def judge_ancestry(self, entry: Table) -> None:
        name = text(entry["name"])
        seen, queue = {name}, [entry]
        while queue:
            current = queue.pop()
            self.judge_disclosure(name, current)
            for ancestor in (found for value in table(current.get("lineage", {})).values() for found in ancestor_names(value)):
                if ancestor in seen or ancestor not in self.entries:
                    continue
                seen.add(ancestor)
                self.judge_ancestor(name, self.entries[ancestor])
                if self.entries[ancestor]["kind"] == "weight":
                    queue.append(self.entries[ancestor])

    def judge_disclosure(self, name: str, weight: Table) -> None:
        lineage, label = table(weight.get("lineage", {})), text(weight["name"])
        for key in ("bases", "teachers"):
            value = lineage.get(key)
            if value in ("unknown", []):
                self.report.add("A-096", name, f"the {key} of {label} are not disclosed")
            elif isinstance(value, dict) and not text(value["none"]).strip():
                self.report.add("A-096", name, f"{label} attests no {key} without a basis")
        if lineage.get("datasets") in ("none", "unknown", []):
            self.report.add("A-096", name, f"the datasets of {label} are not disclosed")
        if "incomplete" in lineage:
            self.report.add("A-096", name, f"the lineage of {label} is incomplete: {lineage['incomplete']}")

    def judge_ancestor(self, name: str, ancestor: Table) -> None:
        if ancestor["kind"] == "project":
            return
        if "licence" not in ancestor or "clearance" not in ancestor:
            self.report.add("A-096", name, f"its ancestor {ancestor['name']} has no licence or territory terms")
            return
        self.judge_territory(ancestor, name)
        if ancestor["kind"] == "weight":
            self.judge_commercial(ancestor, name)


# Judging a bundle.

REMOTE_CODE = re.compile(
    rb"https?://[A-Za-z0-9._~:@%/+-]+\.(?:m?js|cjs|wasm|so|dll|dylib|exe|apk|whl|onnx|onnx_data|safetensors|gguf|tflite|pth?|ckpt|bin|data|tar\.gz|tgz|zip)(?![A-Za-z0-9/])"
)
HEADER = re.compile(r"\.(h|hh|hpp|hxx|lxx|gxx|inl)$", re.IGNORECASE)
ABSOLUTE = re.compile(r"/|[A-Za-z]:")
SCRIPTS = (".js", ".mjs", ".cjs")


def owned_patterns(entry: Table) -> Iterator[str]:
    """Where the files of an entry lie: its own patterns, and the places in which Cargo and npm unpack its packages."""
    yield from texts(entry.get("owns", []))
    for package in texts(entry.get("packages", [])):
        kind, _, rest = package.removeprefix("pkg:").partition("/")
        name, _, version = urllib.parse.unquote(rest).rpartition("@")
        if kind == "cargo":
            yield f"*/registry/src/*/{name}-{version}/*"
        elif kind == "npm":
            yield f"*node_modules/{name}/*"


def is_arcore(entry: Table) -> bool:
    """Whether an entry is com.google.ar:core, and nothing else, on its own terms."""
    packages = texts(entry.get("packages", []))
    return entry.get("licence") == ARCORE_TERMS and bool(packages) and all(package.startswith(ARCORE_PACKAGE) for package in packages)


def base_name(path: str) -> str:
    return path.replace("\\", "/").rpartition("/")[2]


def origin_of(url: str) -> tuple[str, str]:
    parsed = urllib.parse.urlsplit(url)
    return parsed.scheme, parsed.netloc


def download(url: str) -> bytes:
    if not url.startswith("https://"):
        raise CannotCheck(f"{url} is not an HTTPS address")
    try:
        with urllib.request.urlopen(url, timeout=60) as response:
            data: bytes = response.read()
    except OSError as error:
        raise CannotCheck(f"{url}: {error}") from error
    return data


@dataclass
class Rebuild:
    """What a build of the pinned source of a prebuilt library read and gave, or why there is none, as (rule, message)."""

    problem: tuple[str, str] | None = None
    opened: dict[str, str] = field(default_factory=dict)  # by the compiler, each file's content by its name
    read: dict[str, str] = field(default_factory=dict)  # by the programs that made the loader, in the same way
    linked: set[str] = field(default_factory=set)
    products: dict[str, str] = field(default_factory=dict)  # the digest of what the build gave for each file of the package


@dataclass
class Chunk:
    """What one file of the bundler loads with itself, what it loads later, and whether a page starts it."""

    static: set[str]
    lazy: set[str]
    entry: bool


class Bundle:
    """The rules over one built directory, for the entries of one gate."""

    def __init__(self, root: pathlib.Path, gate: Gate) -> None:
        self.root, self.gate, self.report, self.entries = root, gate, gate.report, gate.entries
        index = table(load_json(root / "bundle.json"))
        self.target, self.profile = text(index["target"]), text(index["profile"])
        if self.target not in REPLACE_METHOD:
            raise CannotCheck(f"bundle.json names the unknown target {self.target}")
        self.origin, self.slots = text(index.get("origin", "")), table(index.get("slots", {}))
        self.listed = {text(file["path"]): file for file in tables(index["files"])}
        self.files = {path: file for path, file in self.listed.items() if (root / path).is_file()}
        self.fetches = tables(index["fetches"])
        self.evidence = root / "evidence"
        self.used: set[pathlib.Path] = set()
        # What the application fetches is judged like a file of the bundle, from the copy that the evidence keeps.
        for fetch in self.fetches:
            path = self.fetched_path(text(fetch["url"]))
            if (root / path).is_file():
                self.used.add(root / path)
                self.files[path] = {"entry": fetch.get("entry", ""), "sha256": fetch.get("sha256"), "evidence": fetch.get("evidence", path.removeprefix("evidence/fetched/"))}
        self.owners = [(pattern, name) for name, entry in self.entries.items() for pattern in owned_patterns(entry)]
        self.packages = {package: name for name, entry in self.entries.items() for package in texts(entry.get("packages", []))}
        hosts = [entry for entry in self.entries.values() if entry["status"] == "host-provided" and self.target in items(entry["targets"])]
        self.provided = {library.lower() for entry in hosts for library in texts(entry.get("provides", []))}
        self.composition: dict[str, set[str]] = {}
        # What several files of the bundle share, such as the evidence of libraries that are built together, is judged once.
        self.known_owners: dict[str, str | None] = {}
        self.kept_sources: dict[pathlib.Path, str] = {}
        self.read_sources: set[tuple[str, str, str]] = set()
        self.rebuilds: dict[str, Rebuild] = {}

    def check(self) -> None:
        if (self.profile == "research") != self.gate.research:
            self.report.add("A-153", "bundle.json", f"a {self.profile} build is judged under the other profile")
        self.check_files()
        self.check_fetches()
        self.check_lockfiles()
        self.check_cargo_graph()
        for path in self.files:
            if binary_format(self.data(path)) is not None:
                self.check_binary(path)
            elif self.data(path)[:4] == DEX:
                self.check_dex(path)
            elif path.endswith(SCRIPTS):
                self.check_script(path)
            elif path.endswith((".apk", ".ipa", ".zip")):
                self.check_package_archive(path)
        self.check_linkage()
        self.check_loading()
        self.check_modules()
        self.check_custom_terms()
        self.check_compliance()
        self.check_cards()
        self.check_texts()
        # Evidence that no rule reads would look like a passed check.
        for file in sorted(self.evidence.rglob("*")):
            if file.is_file() and file not in self.used:
                self.report.add("evidence", file.relative_to(self.root).as_posix(), "is read by no rule")

    # Shared lookups.

    def data(self, path: str) -> bytes:
        return (self.root / path).read_bytes()

    def content(self, path: str) -> str:
        return self.data(path).decode("utf-8", "replace")

    def entry_name(self, path: str) -> str:
        return text(self.files[path].get("entry", ""))

    def module_of(self, path: str) -> Table | None:
        """The entry of a file that belongs to a weak-copyleft module."""
        entry = self.entries.get(self.entry_name(path)) if path in self.files else None
        return entry if entry is not None and "module" in entry else None

    def present(self, path: str) -> bool:
        return path in self.files and bool(self.data(path))

    def read_evidence(self, file: pathlib.Path) -> str:
        self.used.add(file)
        return file.read_bytes().decode("utf-8", "replace")

    def require_shipped(self, name: str, subject: str, what: str) -> None:
        entry = self.entries.get(name)
        if entry is None:
            self.report.add("undeclared", subject, f"{what} belongs to no entry of the manifest")
        elif entry["status"] != "shipped":
            self.report.add("status", subject, f"{what} belongs to {name}, which is {entry['status']}")
        elif self.target not in items(entry["targets"]):
            self.report.add("status", subject, f"{what} belongs to {name}, which is not shipped to {self.target}")

    def owner_of(self, path: str) -> str | None:
        """The entry with the longest pattern that matches a path, as a compiler, linker, or bundler wrote it."""
        if path not in self.known_owners:
            slashed = path.replace("\\", "/")
            matches = [(len(pattern), name) for pattern, name in self.owners if fnmatch.fnmatchcase(slashed, pattern)]
            self.known_owners[path] = max(matches)[1] if matches else None
        return self.known_owners[path]

    def pins(self, name: str) -> list[Table]:
        return tables(self.entries.get(name, {}).get("files", []))

    def converted(self, name: str) -> list[Table]:
        """The files that the project made of a weight, which the application fetches in place of the published ones."""
        return [file for form in tables(self.entries.get(name, {}).get("converted", [])) for file in tables(form["files"])]

    # Files and fetches.

    def check_files(self) -> None:
        on_disk = {path.relative_to(self.root).as_posix() for path in self.root.rglob("*") if not path.is_dir() or path.is_symlink()}
        for path in sorted(on_disk - self.listed.keys()):
            if path != "bundle.json" and not path.startswith("evidence/"):
                self.report.add("undeclared", path, "the file is not listed in bundle.json")
        for path in sorted(self.listed.keys() - self.files.keys()):
            self.report.add("integrity", path, "bundle.json lists a file that the bundle lacks")
        for path, file in self.files.items():
            digest, name = hashlib.sha256(self.data(path)).hexdigest(), self.entry_name(path)
            if digest != file.get("sha256"):
                self.report.add("integrity", path, "differs from its digest in bundle.json")
            self.require_shipped(name, path, "the file")
            if found := excluded_tool(base_name(path).partition(".")[0]):
                self.report.add("A-062", path, f"{found} is an excluded tool")
            pins = {pin["sha256"] for pin in self.pins(name) if base_name(text(pin["path"])) == base_name(path)}
            if pins and digest not in pins:
                self.report.add("integrity", path, f"differs from the digest that the manifest pins for {name}")

    def check_fetches(self) -> None:
        for fetch in self.fetches:
            url, name = text(fetch["url"]), text(fetch.get("entry", ""))
            self.require_shipped(name, url, "the fetch")
            for checkpoint, pattern in RESTRICTED_CHECKPOINTS.items():
                if pattern.search(url):
                    self.report.add("A-067", url, f"{checkpoint} is a territory-restricted checkpoint")
            if "sha256" not in fetch:
                self.report.add("integrity", url, "is fetched without a pinned digest")
            elif name in self.entries and "path" not in fetch and fetch["sha256"] not in {pin["sha256"] for pin in (*self.pins(name), *self.converted(name))}:
                self.report.add("integrity", url, f"its digest is none of those that the manifest pins for {name}")
            elif self.needs_content(fetch) and self.fetched_path(url) not in self.files:
                self.report.add("evidence", url, "the code or notice that it fetches is not kept")
            if not url.startswith("https://"):
                self.report.add("integrity", url, "is not fetched over HTTPS")

    def needs_content(self, fetch: Table) -> bool:
        """Whether a fetch brings code or a notice of a shipped entry. A weight is judged by its pins and its model card."""
        entry = self.entries.get(text(fetch.get("entry", "")))
        return entry is not None and entry["status"] == "shipped" and ("path" in fetch or entry["kind"] != "weight")

    @staticmethod
    def fetched_path(url: str) -> str:
        return "evidence/fetched/" + re.sub(r"^\w+://", "", url)

    # Dependency graphs.

    def check_lockfiles(self) -> None:
        for file in sorted(self.evidence.rglob("*")):
            reader = LOCKFILE_READERS.get(file.name)
            if reader is None or file.is_relative_to(self.evidence / "compiled"):
                continue
            subject, content = file.relative_to(self.root).as_posix(), self.read_evidence(file)
            try:
                packages = sorted(set(reader(content)))
            except (ValueError, KeyError, CannotCheck) as error:
                raise CannotCheck(f"{subject}: {error}") from error
            for package in packages:
                self.check_package(package, subject)
            if reader is read_npm_lock:
                for package, stated in npm_packages(content):
                    self.compare_licence(package, stated)
            with_geogram = "pkg:cmake/geogram" in packages or "GEOGRAM_WITH_" in content
            without_tetgen = re.search(r"^GEOGRAM_WITH_TETGEN:\w+=(OFF|0|FALSE|NO|N)$", content, re.MULTILINE | re.IGNORECASE)
            if file.name == "CMakeCache.txt" and with_geogram and not without_tetgen:
                self.report.add("A-062", subject, "TetGen is an excluded tool, and Geogram is configured without -DGEOGRAM_WITH_TETGEN=OFF")

    def check_package(self, package: str, subject: str) -> None:
        name = self.packages.get(package)
        if found := excluded_tool(package_name(package)):
            self.report.add("A-062", subject, f"{found} is an excluded tool")
        elif name is None:
            self.report.add("undeclared", subject, f"{package} has no entry")
        elif self.entries[name]["status"] not in ("shipped", "build-only"):
            self.report.add("status", subject, f"{package} belongs to {name}, which is {self.entries[name]['status']}")

    def check_cargo_graph(self) -> None:
        """Walk Cargo's graph for the target from the workspace, through normal dependencies and not into macros."""
        file = self.evidence / "cargo-metadata.json"
        if not file.is_file():
            if any(self.evidence.rglob("Cargo.lock")):
                self.report.add("evidence", file.name, "is missing, so the crates linked for the target are unknown")
            return
        metadata = table(json.loads(self.read_evidence(file)))
        packages = {text(package["id"]): package for package in tables(metadata["packages"])}
        members = set(texts(metadata["workspace_members"]))
        edges = {
            text(node["id"]): [text(dep["pkg"]) for dep in tables(node["deps"]) if any(kind["kind"] is None for kind in tables(dep["dep_kinds"]))]
            for node in tables(table(metadata["resolve"])["nodes"])
        }
        linked, queue = set(members), list(members)
        while queue:
            for found in edges[queue.pop()]:
                macro = any("proc-macro" in texts(built["kind"]) for built in tables(packages[found]["targets"]))
                if found not in linked and not macro:
                    linked.add(found)
                    queue.append(found)
        for identifier in sorted(edges.keys() - members):
            self.check_crate(packages[identifier], identifier in linked)

    def check_crate(self, package: Table, linked: bool) -> None:
        url, stated = f"pkg:cargo/{package['name']}@{package['version']}", package.get("license")
        name = self.packages.get(url)
        if name is None:
            rule = "A-098" if isinstance(stated, str) and MPL in stated else "undeclared"
            self.report.add(rule, url, "is linked without an entry" if linked else "is used by the build without an entry that discloses it")
            return
        if linked:
            self.require_shipped(name, url, "the linked crate")
        self.compare_licence(url, stated)

    def compare_licence(self, package: str, stated: object) -> None:
        """Compare the licence field of a package's metadata, where it has one, with its entry's."""
        name = self.packages.get(package)
        if name is None or not isinstance(stated, str):
            return
        declared = text(self.entries[name].get("stated_licence", self.entries[name].get("licence", "")))
        try:
            if canonical(stated) != canonical(declared):
                self.report.add("declared-licence", package, f"states {stated}, but {name} is declared as {declared}")
        except BadExpression as error:
            self.report.add("declared-licence", package, str(error))

    # What each binary and script was made from.

    def check_binary(self, path: str) -> None:
        entry = self.entries.get(self.entry_name(path))
        if entry is None or entry["status"] != "shipped":
            return  # reported by check_files
        evidence = text(self.files[path].get("evidence", path))
        compiled = self.evidence / "compiled" / evidence
        if "prebuilt" in entry:
            self.check_prebuilt(path, entry)
        elif any(compiled.rglob("*.d")):
            self.check_opened(path, compiled)
            self.check_link_map(path, evidence)
        elif "statement" in entry:
            self.check_statement(path, entry)
        else:
            self.report.add("undeclared", path, "has neither a compiler's file list nor a publisher's statement")

    def check_dex(self, path: str) -> None:
        """Judge bytecode by the archives of classes that it was made from. Each class of it comes from one of them, and each archive is the project's own, whose classes name the sources that the compiler read, or what the manifest pins for the entry that it is named after."""
        evidence = text(self.files[path].get("evidence", path))
        compiled = self.evidence / "compiled" / evidence
        self.check_opened(path, compiled)
        sources = {base_name(name).encode() for file in compiled.glob("*.d") for name in depfile_paths(self.read_evidence(file))}
        held: set[str] = set()
        for file in sorted((self.evidence / "dexed" / evidence).glob("*.jar")):
            self.used.add(file)
            name, content = file.stem, file.read_bytes()
            self.require_shipped(name, path, file.name)
            self.composition.setdefault(path, set()).add(name)
            own = name in self.entries and self.entries[name]["kind"] == "project"
            if not own and hashlib.sha256(content).hexdigest() not in {pin["sha256"] for pin in self.pins(name)}:
                self.report.add("integrity", path, f"was made from classes that differ from those that the manifest pins for {name}")
            with zipfile.ZipFile(io.BytesIO(content)) as archive:
                for member in archive.namelist():
                    if member.endswith(".class") and not member.startswith("META-INF/"):
                        held.add(member.removesuffix(".class"))
                        if own and not any(source in archive.read(member) for source in sources):
                            self.report.add("undeclared", path, f"{member} names no source that the compiler read")
        for name in sorted(dex_classes(self.data(path)) - held):
            made_for = name
            while made_for not in held and MADE_BY_D8.search(made_for):
                made_for = MADE_BY_D8.sub("", made_for)
            if made_for not in held:
                self.report.add("undeclared", path, f"holds the class {name}, which is in none of the archives that it was made from")

    def check_package_archive(self, path: str) -> None:
        """Hold the code in a packaged application against the files of the bundle, where the other rules judge it."""
        known = {file.get("sha256") for file in self.files.values()}
        with zipfile.ZipFile(io.BytesIO(self.data(path))) as archive:
            for member in archive.infolist():
                content = b"" if member.is_dir() else archive.read(member)
                code = binary_format(content) is not None or content[:4] == DEX
                if member.is_dir() or (not code and PACKED_DATA.fullmatch(member.filename)):
                    continue
                if hashlib.sha256(content).hexdigest() not in known:
                    self.report.add("undeclared", path, f"packs {member.filename}, which is no file of the bundle")

    def check_opened(self, path: str, compiled: pathlib.Path) -> None:
        sources = compiled / "sources"
        depfiles = [file for file in compiled.rglob("*.d") if not file.is_relative_to(sources)]
        opened = {name for file in depfiles for name in depfile_paths(self.read_evidence(file))}
        if not opened:
            self.report.add("evidence", path, "its compiler's file list names no file")
        for name in sorted(opened):
            relative = pathlib.PurePosixPath(re.sub(r"^[A-Za-z]:", "", name.replace("\\", "/")).lstrip("/"))
            kept = sources / relative
            if ".." in relative.parts or not (kept in self.kept_sources or kept.is_file()):
                self.report.add("evidence", path, f"the compiler opened {name}, whose content is not kept")
                continue
            if kept not in self.kept_sources:
                self.kept_sources[kept] = self.read_evidence(kept)
            self.check_source(path, name, self.kept_sources[kept])

    def check_source(self, path: str, source: str, content: str) -> None:
        """Attribute a file that went into a shipped one to its entry, and read what it says about its licence."""
        name = self.owner_of(source)
        if name is None:
            self.report.add("undeclared", path, f"{source} went into it, but belongs to no entry")
            return
        self.attribute(path, name, source, linked=False)
        if (name, source, content) not in self.read_sources:
            self.read_sources.add((name, source, content))
            self.check_text(content, [self.entries[name]], source)

    def attribute(self, path: str, name: str, source: str, linked: bool) -> None:
        """Record that a file or object of an entry went into a shipped file, and judge whether it may."""
        entry = self.entries[name]
        if entry["kind"] == "platform":
            if not ABSOLUTE.match(source):
                self.report.add("A-034", path, f"{source} is a copy of a file of {name}, which only the platform may supply")
            return
        self.require_shipped(name, path, source)
        self.composition.setdefault(path, set()).add(name)
        if "module" not in entry or name == self.entry_name(path):
            return
        if path in texts(table(entry["module"])["loaded_by"]) and HEADER.search(source) and not linked:
            return  # an adapter compiles against the module's interface
        self.report.add("A-016", path, f"{'links' if linked else 'contains'} {source} of the weak-copyleft module {name}")

    def check_link_map(self, path: str, evidence: str) -> None:
        file = self.evidence / "linked" / f"{evidence}.map"
        if binary_format(self.data(path)) == "archive":
            return  # an archive is not linked yet
        objects = linked_objects(self.read_evidence(file)) if file.is_file() else set()
        if not objects:
            self.report.add("evidence", path, "has no linker map in a known format")
        self.check_objects(path, objects)

    def check_objects(self, path: str, objects: set[str]) -> None:
        """Attribute what a linker put into a file to its entries."""
        for item in sorted(objects):
            # A dynamic library is not linked in, and is judged by the load table. A framework's binary has no ending that shows what it is, so the platform's list of what it provides names it.
            if is_library_name(item) or item.lower() in self.provided:
                continue
            name = self.owner_of(item)
            if name is None:
                self.report.add("undeclared", path, f"{item} was linked into it, but belongs to no entry")
            else:
                self.attribute(path, name, item, linked=True)

    def check_statement(self, path: str, entry: Table) -> None:
        name, statement = text(entry["name"]), table(entry["statement"])
        if statement["source_published"] is not False:
            self.report.add("undeclared", path, "offers only a statement of its third-party code although its source is published")
        parts: list[Table] = [{"name": item["name"], "kind": "native-library", "licence": item["licence"]} for item in tables(statement["items"])]
        file = self.evidence / "statements" / f"{name}.txt"
        if not file.is_file():
            self.report.add("evidence", path, "its publisher's statement is not kept")
        else:
            if hashlib.sha256(file.read_bytes()).hexdigest() != statement["sha256"]:
                self.report.add("integrity", path, "its publisher's statement differs from the pinned one")
            self.check_text(self.read_evidence(file), [entry, *parts], f"statement of {name}")
        # The terms of the library cover the library alone, so each part of it is judged as an ordinary component.
        for part, item in zip(parts, tables(statement["items"]), strict=True):
            self.gate.judge_expression(part, text(item["licence"]), texts(item.get("elected", [])), f"{name}: {item['name']}")

    def check_prebuilt(self, path: str, entry: Table) -> None:
        """Judge a prebuilt library by what the compiler opened and the linker linked in a build of its pinned source."""
        rebuild = self.rebuild_of(path, entry)
        if rebuild is None:
            return
        if not rebuild.opened:
            self.report.add("evidence", path, "the build of its pinned source writes no compiler's file list")
        for source, content in sorted(rebuild.opened.items()):
            self.check_source(path, source, content)
        if "map" in table(entry["prebuilt"]):
            if not rebuild.linked:
                self.report.add("evidence", path, "the build of its pinned source writes no linker map in a known format")
            self.check_objects(path, rebuild.linked)

    def check_loader_source(self, path: str, entry: Table) -> None:
        """Judge the script of a prebuilt module by what the programs that made it read. That says nothing of a script which the build does not reproduce."""
        rebuild = self.rebuild_of(path, entry)
        if rebuild is None:
            return
        if path not in rebuild.products:
            self.report.add("undeclared", path, "has no source map, and the build of its module's pinned source gives no such script")
        if not rebuild.read:
            self.report.add("evidence", path, "the build of its pinned source reads no script")
        for source, content in sorted(rebuild.read.items()):
            self.check_source(path, source, content)

    def rebuild_of(self, path: str, entry: Table) -> Rebuild | None:
        """The build of an entry's pinned source, made once, or None with the reason reported when it is of no use for the file."""
        name = text(entry["name"])
        if name not in self.rebuilds:
            self.rebuilds[name] = self.rebuild(name, table(entry["prebuilt"]))
        rebuild = self.rebuilds[name]
        if rebuild.problem is None and rebuild.products.get(path, self.files[path]["sha256"]) == self.files[path]["sha256"]:
            return rebuild
        rule, message = rebuild.problem or ("evidence", "the build of its pinned source gives another file")
        self.report.add(rule, path, message)
        return None

    def rebuild(self, name: str, prebuilt: Table) -> Rebuild:
        """Build the pinned source of a prebuilt library, only to learn what goes into it."""
        with tempfile.TemporaryDirectory(prefix="licence-build-") as folder:
            scratch = pathlib.Path(folder).resolve()
            tree, temporary, reads = scratch / "tree", scratch / "tmp", scratch / "reads"
            temporary.mkdir()
            for source in ({**prebuilt, "path": "."}, *tables(prebuilt.get("with", []))):
                digest = text(source["sha256"])
                kept = self.evidence / "archives" / digest
                self.used.add(kept)
                data = kept.read_bytes() if kept.is_file() else download(text(source["archive"]))
                if hashlib.sha256(data).hexdigest() != digest:
                    return Rebuild(("integrity", "the source archive differs from its pinned digest"))
                archive = scratch / "archive"
                archive.write_bytes(data)
                with tarfile.open(archive) as packed:
                    packed.extractall(tree / text(source["path"]), filter="data")
            recorder = pathlib.Path(__file__).with_name("record_reads.mjs").resolve().as_uri()
            variables = {**os.environ, "TMPDIR": str(temporary), "NODE_OPTIONS": f"--import={recorder}", "PHOTO_TO_SOLID_READS": str(reads), "PHOTO_TO_SOLID_SCRIPTS": str(pathlib.Path(__file__).resolve().parent)}
            for command in items(prebuilt["build"]):
                try:
                    subprocess.run(texts(command), cwd=tree, env=variables, capture_output=True, text=True, check=True)
                except (OSError, subprocess.CalledProcessError) as error:
                    detail = error.stderr.strip()[-300:] if isinstance(error, subprocess.CalledProcessError) else ""
                    return Rebuild(("evidence", f"the build of its pinned source fails: {error} {detail}"))

            def contents(names: Iterable[str], beside: pathlib.Path) -> dict[str, str]:
                found = {}
                for opened in names:
                    file = (beside / opened).resolve()
                    label = file.relative_to(tree).as_posix() if file.is_relative_to(tree) else file.as_posix()
                    found[label] = file.read_bytes().decode("utf-8", "replace")
                return found

            rebuild = Rebuild(read=contents(reads.read_text(encoding="utf-8").splitlines(), tree) if reads.is_file() else {})
            # Thousands of objects open the same headers, and each is read once.
            opened = {name for file in tree.rglob(text(prebuilt["depfiles"])) for name in depfile_paths(file.read_text(encoding="utf-8"))}
            rebuild.opened = contents(opened, tree)
            if "map" in prebuilt and (tree / text(prebuilt["map"])).is_file():
                rebuild.linked = linked_objects((tree / text(prebuilt["map"])).read_text(encoding="utf-8", errors="replace"))
            for file_name, made in table(prebuilt.get("products", {})).items():
                rebuild.products[f"{name}/{file_name}"] = hashlib.sha256((tree / text(made)).read_bytes()).hexdigest()
            return rebuild

    def check_script(self, path: str) -> None:
        entry = self.entries.get(self.entry_name(path))
        if entry is not None and entry["status"] == "shipped" and "prebuilt" in entry:
            self.check_loader_source(path, entry)
            return
        file = self.evidence / "maps" / f"{self.files[path].get('evidence', path)}.map"
        if not file.is_file():
            self.report.add("undeclared", path, "has no source map, so what it contains is unknown")
            return
        source_map = table(json.loads(self.read_evidence(file)))
        sources, contents = texts(source_map["sources"]), items(source_map.get("sourcesContent", []))
        for index, source in enumerate(sources):
            content = contents[index] if index < len(contents) else None
            if isinstance(content, str):
                self.check_source(path, source, content)
            else:
                self.report.add("evidence", path, f"the source map does not hold the content of {source}")

    # What is loaded, and when.

    def check_linkage(self) -> None:
        shipped = {base_name(path).lower(): path for path in self.files}
        for path in self.files:
            for library in sorted(needed_libraries(self.data(path))):
                name = base_name(library).lower()
                if name in shipped:
                    self.check_loader(path, shipped[name], "start-up linkage")
                elif not self.provided & {name, library.lower()}:
                    self.report.add("A-034", path, f"asks for {library}, which neither the bundle nor a host-provided entry supplies")

    def check_loader(self, loader: str, loaded: str, how: str) -> None:
        """A weak-copyleft module is loaded only by the exact export."""
        module = self.module_of(loaded)
        if module is not None and self.module_of(loader) is not module and loader not in texts(table(module["module"])["loaded_by"]):
            self.report.add("A-097", loaded, f"is loaded by {loader} through its {how}")

    def check_loading(self) -> None:
        chunks = self.chunk_graph()
        eager = {file: "entry chunk" for file, chunk in chunks.items() if chunk.entry}
        for path in self.files:
            if path.endswith(".html"):
                page = PageLinks()
                page.feed(self.content(path))
                for address in page.loads:
                    eager.setdefault(self.resolve(path, address), "preload list")
                for address, pin in page.integrity:
                    self.check_integrity_attribute(path, self.resolve(path, address), pin)
            elif path.endswith(SCRIPTS):
                for address in re.findall(r"[\"']?url[\"']?\s*:\s*[\"']([^\"']+)[\"']", self.precache_list(path) or ""):
                    eager.setdefault(self.resolve(path, address), "precache list")
        queue = list(eager)
        while queue:
            current = queue.pop()
            for found in chunks[current].static if current in chunks else ():
                if found not in eager:
                    eager[found] = eager[current]
                    queue.append(found)
        for file, how in eager.items():
            if module := self.module_of(file):
                self.report.add("A-097", file, f"the weak-copyleft module {module['name']} is loaded with the application through its {how}")
        for file, chunk in chunks.items():
            for found in chunk.static | chunk.lazy:
                if found not in eager:
                    self.check_loader(file, found, "imports")

    def resolve(self, page: str, address: str) -> str:
        """The bundle path that an address in a page or script names, or the address itself for another origin."""
        parsed = urllib.parse.urlsplit(address)
        if parsed.netloc and origin_of(address) != origin_of(self.origin):
            return address
        return urllib.parse.unquote(urllib.parse.urljoin("/" + page, parsed.path)).lstrip("/")

    def chunk_graph(self) -> dict[str, Chunk]:
        file = self.evidence / "chunks.json"
        if not file.is_file():
            if any(path.endswith(SCRIPTS) for path in self.listed):
                self.report.add("evidence", file.name, "is missing, so what the application loads at the start is unknown")
            return {}
        manifest = {key: table(chunk) for key, chunk in table(json.loads(self.read_evidence(file))).items()}

        def files(chunk: Table, key: str) -> set[str]:
            return {text(manifest[found]["file"]) for found in texts(chunk.get(key, []))}

        graph = {
            text(chunk["file"]): Chunk(
                files(chunk, "imports") | set(texts(chunk.get("css", []))) | set(texts(chunk.get("assets", []))),
                files(chunk, "dynamicImports"),
                chunk.get("isEntry") is True,
            )
            for chunk in manifest.values()
        }
        for path in self.files:
            if path.endswith(SCRIPTS) and path in self.listed and path not in graph and self.precache_list(path) is None:
                self.report.add("evidence", path, "the bundler's manifest does not list the script")
        return graph

    def precache_list(self, path: str) -> str | None:
        """The list that a service worker built with Workbox hands to precacheAndRoute, or None for another script."""
        content = self.content(path)
        if match := re.search(r"precacheAndRoute\(\s*(\[.*?\])\s*[,)]", content, re.DOTALL):
            return match[1]
        if re.search(r"addEventListener\(\s*[\"']install[\"']", content):
            self.report.add("evidence", path, "is a service worker whose precache list cannot be read")
        return None

    def check_integrity_attribute(self, page: str, file: str, pin: str) -> None:
        if file not in self.files:
            self.report.add("integrity", page, f"pins {file}, which the bundle lacks")
            return
        for part in pin.split():
            algorithm, _, value = part.partition("-")
            known = algorithm in ("sha256", "sha384", "sha512")
            if not known or base64.b64encode(hashlib.new(algorithm, self.data(file)).digest()).decode() != value:
                self.report.add("integrity", page, f"its integrity attribute does not match {file}")

    # Weak-copyleft modules.

    def check_modules(self) -> None:
        in_use = {self.entry_name(path) for path in self.files}
        for entry in self.gate.shipped(self.target):
            if "module" in entry and entry["name"] in in_use:
                name, module = text(entry["name"]), table(entry["module"])
                replace = table(module["replace"]).get(self.target)
                if replace is None:
                    self.report.add("A-016", name, f"gives no way to replace it on {self.target}")
                else:
                    self.check_replacement(name, table(replace))
                self.check_module_source(name, module)

    def check_replacement(self, name: str, replace: Table) -> None:
        method, files = text(replace["method"]), texts(replace["files"])
        if method != REPLACE_METHOD[self.target]:
            self.report.add("A-016", name, f"is replaced by a {method}, but {self.target} needs a {REPLACE_METHOD[self.target]}")
            return
        if not files:
            self.report.add("A-016", name, "names no file that the user replaces")
        for file in files:
            if not self.present(file):
                self.report.add("A-016", name, f"the bundle lacks {file}, which its replacement needs")
            elif method != "relink-kit" and self.entry_name(file) != name:
                self.report.add("A-016", name, f"{file} is not a file of the module alone")
            elif method == "dynamic-library" and not is_loadable(self.data(file)):
                self.report.add("A-016", name, f"{file} is not a dynamic library")
        if method == "relink-kit" and not ("script" in replace and self.present(text(replace["script"]))):
            self.report.add("A-016", name, "its relink kit has no script")

    def check_module_source(self, name: str, module: Table) -> None:
        source = table(module["source"])
        if not self.present(text(module["terms"])):
            self.report.add("A-044", name, "lacks terms that permit modification and debugging")
        for key, what in (("commit", "pinned commit"), ("patches", "patches"), ("build_scripts", "build scripts")):
            if key not in source:
                self.report.add("A-044", name, f"its source lacks its {what}")
        for file in texts(source.get("patches", [])) + texts(source.get("build_scripts", [])):
            if not self.present(file):
                self.report.add("A-044", name, f"the bundle lacks {file}")
        if "archive" in source:
            if not self.present(text(source["archive"])):
                self.report.add("A-044", name, f"the bundle lacks its source {source['archive']}")
        elif "url" in source and self.target in MOBILE:
            self.report.add("A-044", name, "a native mobile module must have its source packaged")
        elif "url" in source:
            if origin_of(text(source["url"])) != origin_of(self.origin):
                self.report.add("A-044", name, "its source is served from another place than the module")
        else:
            offer = "written_offer" in source
            self.report.add("A-044", name, "a written offer does not replace its source" if offer else "has no corresponding source")

    # Kinds with their own terms.

    def check_custom_terms(self) -> None:
        maps = {file.name: linked_objects(self.read_evidence(file)) for file in (self.evidence / "linked").rglob("*.map")}
        shipped = {text(entry["name"]): entry for entry in self.gate.shipped(self.target)}
        composed = {name for names in self.composition.values() for name in names}
        for name, entry in shipped.items():
            own = [path for path in self.files if self.entry_name(path) == name and not path.startswith("licences/")]
            if entry["kind"] == "toolchain-runtime":
                if own:
                    self.report.add("A-034", name, f"toolchain-runtime terms do not cover the bundled file {own[0]}")
                missing = sorted(file for file, objects in maps.items() if name not in {self.owner_of(item) for item in objects})
                if missing and len(missing) < len(maps):
                    self.report.add("A-034", name, f"the toolchain does not add it to every binary: {', '.join(missing)}")
            elif entry["kind"] == "purchased-grant" and (own or name in composed) and self.slots.get(EXACT_KERNEL_SLOT) != name:
                self.report.add("A-034", name, "a purchased grant covers only the kernel in the exact-kernel slot")
            elif entry["kind"] == "vendor-library" and own and entry.get("loaded_by") not in shipped:
                self.report.add("A-034", name, "the runtime that loads it is not shipped")

    # Notices.

    def check_compliance(self) -> None:
        present = {self.entry_name(path) for path in self.files if not path.startswith("licences/")}
        present |= {text(fetch.get("entry", "")) for fetch in self.fetches}
        present |= {name for names in self.composition.values() for name in names}
        for entry in self.gate.shipped(self.target):
            name = text(entry["name"])
            if entry["kind"] == "project" or name not in present:
                continue
            prefix = f"licences/{name}/"
            files = {path.removeprefix(prefix).upper(): self.content(path) for path in self.files if path.startswith(prefix)}
            for fetch in self.fetches:
                path, kept = text(fetch.get("path", "")), self.fetched_path(text(fetch["url"]))
                if path.startswith(prefix) and kept in self.files:
                    files[path.removeprefix(prefix).upper()] = self.content(kept)
            held = {kind: "\n".join(content for file, content in files.items() if file.startswith(kind)).strip() for kind in ("LICENSE", "COPYRIGHT", "NOTICE", "EXCEPTION")}
            if not held["LICENSE"]:
                self.report.add("A-044", name, "lacks its licence text")
            if not re.search(r"copyright|\N{COPYRIGHT SIGN}|public domain", held["COPYRIGHT"] + held["LICENSE"] + held["NOTICE"], re.IGNORECASE):
                self.report.add("A-044", name, "lacks its copyright notice")
            if entry.get("notice_file") and not held["NOTICE"]:
                self.report.add("A-044", name, "lacks its NOTICE file")
            if "module" in entry and " WITH " in text(entry.get("licence", "")) and not held["EXCEPTION"]:
                self.report.add("A-044", name, "lacks the text of its licence exception")

    # Model cards and embedded texts.

    def check_cards(self) -> None:
        present = {text(item.get("entry", "")) for item in (*self.files.values(), *self.fetches)}
        for entry in self.gate.shipped(self.target):
            name = text(entry["name"])
            if entry["kind"] != "weight" or name not in present:
                continue
            file = self.evidence / "cards" / f"{name}.md"
            if not file.is_file():
                self.report.add("evidence", name, "its model card is not kept")
                continue
            pins = {terms["sha256"] for terms in tables(table(entry.get("clearance", {})).get("terms", []))}
            if pins and hashlib.sha256(file.read_bytes()).hexdigest() not in pins:
                self.report.add("integrity", name, "its model card is not among its pinned terms")
            self.check_card(entry, self.read_evidence(file))

    def check_card(self, entry: Table, card: str) -> None:
        name, metadata, lineage = text(entry["name"]), front_matter(card), table(entry.get("lineage", {}))
        self.check_text(card, [entry], f"model card of {name}")
        declared = {*texts(entry.get("conflicting_licences", [])), text(entry.get("licence", ""))}
        for licence in sorted({HUB_LICENCES.get(value.lower(), value) for value in metadata.get("license", [])} - declared):
            self.report.add("declared-licence", name, f"its model card states {licence}, but it is declared as {entry.get('licence')}")
        for key, listed in (("datasets", "datasets"), ("base_model", "bases")):
            found = [self.entries[ancestor] for ancestor in ancestor_names(lineage.get(listed)) if ancestor in self.entries]
            known = {re.sub(r"@[^/]*$", "", package).lower() for ancestor in found for package in texts(ancestor.get("packages", []))}
            for value in metadata.get(key, []):
                if not any(package.endswith("/" + value.lower()) for package in known):
                    self.report.add("undeclared", name, f"its model card names {value}, which is not among its {listed}")

    def check_texts(self) -> None:
        known = {text(fetch["url"]) for fetch in self.fetches}
        for path in self.files:
            data = self.data(path)
            notice = path.startswith("licences/") and path.count("/") > 1
            if base_name(path) == LICENCE_LIST and not notice:
                self.check_licence_list(path, data)
                continue
            owner = self.entries.get(path.split("/")[1] if notice else self.entry_name(path))
            if b"\0" not in data[:4096]:
                self.check_text(data.decode("utf-8", "replace"), [owner] if owner else [], path)
            for address in sorted({match.group().decode() for match in REMOTE_CODE.finditer(data)}):
                if address not in known and not notice:
                    self.report.add("undeclared", path, f"names {address}, which is not among the fetches of bundle.json")

    def check_licence_list(self, path: str, data: bytes) -> None:
        """Hold the list of licences that the application shows against the texts of the bundle, which the other rules judge. A list of other text would show the user something that nothing has judged."""

        def lines(content: str) -> list[str]:
            return content.split("\n") if "\r" not in content else content.replace("\r\n", "\n").replace("\r", "\n").split("\n")

        kept: dict[tuple[str, str], list[str]] = {}
        for file in self.files:
            if file.startswith("licences/") and file.count("/") > 1:
                _, name, rest = file.split("/", 2)
                kept[name, rest] = lines(self.data(file).decode("utf-8", "replace"))
        try:
            shown = {(text(component["name"]), file): lines(text(content)) for component in tables(json.loads(data)) for file, content in table(component["texts"]).items()}
        except (ValueError, KeyError, TypeError) as error:
            self.report.add("A-044", path, f"is no list of licences: {error}")
            return
        for name, file in sorted(kept.keys() | shown.keys()):
            if kept.get((name, file)) != shown.get((name, file)):
                self.report.add("A-044", path, f"does not show licences/{name}/{file} as the bundle holds it")

    def check_text(self, content: str, owners: list[Table], subject: str) -> None:
        """Compare what a text says about licence and territory with the entries that it belongs to."""
        if any(owner["kind"] == "platform" for owner in owners):
            return  # A-016: the platform's own files pass whatever their licence
        if match := TERRITORY.search(content):
            self.report.add("A-014", subject, f"excludes the UK or the EU: {' '.join(match.group().split())[:120]}")
        families = {family for family, pattern in FAMILIES.items() if pattern.search(content)}
        declared: set[str] = set()
        try:
            for tag in SPDX_TAG.finditer(content):
                families |= {family_of(licence.identifier) for licence in leaves(parse_expression(tag[1]))}
            for owner in owners:
                for source in [*texts(owner.get("conflicting_licences", [])), *([text(owner["licence"])] if "licence" in owner else [])]:
                    declared |= {family_of(licence.identifier) for licence in leaves(parse_expression(source))}
        except BadExpression as error:
            self.report.add("declared-licence", subject, str(error))
        if "LGPL" in declared:
            declared.add("GPL")  # LGPL-3.0 supplements the GPL and ships with its text
        for family in sorted(families - declared):
            names = ", ".join(sorted(text(owner["name"]) for owner in owners)) or "no entry"
            self.report.add(FAMILY_RULE.get(family, "declared-licence"), subject, f"states a licence of the family {family}, which {names} does not declare")


# Manifests.


def read_manifest(path: pathlib.Path, report: Report) -> dict[str, Table]:
    """The entries of a manifest by name, or none, with the errors reported, when it breaks the schema."""
    value, schema = load_json(path), table(load_json(SCHEMA))
    errors = list(schema_errors(value, schema, schema, path.name))
    for error in errors:
        where, _, message = error.partition(": ")
        report.add("schema", where, message)
    if errors:
        return {}
    entries: dict[str, Table] = {}
    for entry in tables(table(value)["entries"]):
        name = text(entry["name"])
        if name in entries:
            report.add("schema", name, "is declared twice")
        entries[name] = entry
    return entries


def effective(shipped: dict[str, Table], research: dict[str, Table], report: Report) -> dict[str, Table]:
    """The entries of a research build. One that both manifests hold counts as the research manifest has it."""
    for name in sorted(shipped.keys() & research.keys()):
        if shipped[name]["status"] != "recorded":
            report.add("precedence", name, f"is {shipped[name]['status']} in the shipped manifest, so the research manifest cannot hold it too")
    return shipped | research


def check_components(entries: dict[str, Table], components: pathlib.Path, manifest: str, report: Report) -> None:
    for name in texts(table(load_json(components))[manifest]):
        if name not in entries:
            report.add("components", name, "the architecture names it, but the manifest has no entry for it")


LEGAL_REVIEW_FIELDS = ("class", "build_digest", "host", "date", "passing_checks", "reviewer", "items", "decision")


def check_legal_review(path: pathlib.Path, report: Report) -> None:
    """Require every field of a legal-review record. Its decision is not read, since it overrides no verdict."""
    for record in tables(table(load_json(path))["records"]):
        if "reviewer" in record or "decision" in record:
            for key in LEGAL_REVIEW_FIELDS:
                if not record.get(key):
                    report.add("schema", path.name, f"a legal-review record lacks {key}")


def main(arguments: Iterable[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Judge a provenance manifest and the bundle built from it.",
        epilog="Exits 0 when nothing breaks a rule, 1 with one line for each violation, and 2 when the check could not run. The head of this script describes what a bundle holds.",
    )
    parser.add_argument("--manifest", type=pathlib.Path, required=True, help="the manifest of the shipped profile")
    parser.add_argument("--research-manifest", type=pathlib.Path, default=ROOT / "manifests" / "research.json", help="what a research build adds")
    parser.add_argument("--profile", choices=("shipped", "research"), default="shipped", help="shipped (the default) judges what users get, research the separate non-commercial build")
    parser.add_argument("--effective-manifest", type=pathlib.Path, help="write the manifest that the profile results in to this file")
    parser.add_argument("--components", type=pathlib.Path, default=COMPONENTS, help="the entries that each manifest must hold, read with --manifest-only")
    parser.add_argument("--legal-review", type=pathlib.Path, help="a support matrix whose legal-review records are checked for completeness and change no verdict")
    what = parser.add_mutually_exclusive_group(required=True)
    what.add_argument("--bundle", type=pathlib.Path, help="the directory of one built target, with its bundle.json and evidence")
    what.add_argument("--manifest-only", action="store_true", help="judge the manifest alone, and require every component that the architecture names")
    options = parser.parse_args(None if arguments is None else list(arguments))
    report, research = Report(), options.profile == "research"
    try:
        entries = read_manifest(options.manifest, report)
        added = read_manifest(options.research_manifest, report) if research else {}
        broken = bool(report.violations)
        if options.manifest_only and not broken:
            check_components(entries, options.components, "deps", report)
            if research:
                check_components(added, options.components, "research", report)
        entries = effective(entries, added, report)
        if options.legal_review:
            check_legal_review(options.legal_review, report)
        gate = Gate(entries, research, report)
        if not broken:
            gate.judge_all()
            if options.bundle:
                Bundle(options.bundle, gate).check()
        if options.effective_manifest and not broken:
            options.effective_manifest.write_text(json.dumps({"schema": 1, "entries": list(entries.values())}, indent=2) + "\n", encoding="utf-8")
    except (CannotCheck, OSError, KeyError, ValueError, tarfile.TarError) as error:
        detail = f"the bundle or its evidence lacks the field {error}" if isinstance(error, KeyError) else str(error)
        print(f"check_licences.py: could not check: {detail}", file=sys.stderr)
        return 2
    for rule, subject, message in report.violations:
        print(f"{rule}: {subject}: {message}")
    count, what_was_judged = len(report.violations), f"{len(entries)} entries, {options.bundle or 'manifest only'}, {options.profile} profile"
    print(f"check_licences.py: {f'{count} violations' if count else 'passed'} ({what_was_judged})", file=sys.stderr)
    return 1 if report.violations else 0


if __name__ == "__main__":
    sys.exit(main())
