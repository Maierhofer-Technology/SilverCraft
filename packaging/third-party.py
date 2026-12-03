#!/usr/bin/env python3
"""Regenerate the distribution notices from the locally cached, locked Cargo graph."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import struct
import subprocess
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
REPORT = ROOT / "packaging/third-party-notices.txt"
SUPPLEMENT = ROOT / "packaging/third-party-supplement.json"
LICENSE_NAME = re.compile(r"^(licen[cs]e|copying|unlicense|copyright|notice)([-_.].*)?$", re.I)


def digest(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def font_notices(path):
    """Read copyright, trademark, and license records from the OpenType name table."""
    data = path.read_bytes()
    count = struct.unpack_from(">H", data, 4)[0]
    for i in range(count):
        tag, _, offset, _ = struct.unpack_from(">4sIII", data, 12 + i * 16)
        if tag == b"name":
            break
    else:
        raise ValueError(f"Missing font name table: {path.name}")
    _, count, strings = struct.unpack_from(">HHH", data, offset)
    notices = set()
    for i in range(count):
        platform, _, _, name_id, length, start = struct.unpack_from(">6H", data, offset + 6 + 12 * i)
        if name_id not in {0, 7, 13, 14} or platform not in {0, 1, 3}:
            continue
        start += offset + strings
        value = data[start:start+length].decode("mac_roman" if platform == 1 else "utf-16-be")
        notices.add((name_id, value))
    return "\n".join(text for _, text in sorted(notices))


def package_notices(package, supplement):
    name = package["name"]
    root = Path(package["manifest_path"]).parent
    texts = {}
    primary = False
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root)
        if not path.is_file():
            continue
        if path.suffix.lower() in {".ttf", ".otf"}:
            text = font_notices(path)
            if text:
                texts[f"{relative.as_posix()} (embedded font metadata)"] = text
        elif path.suffix == ".xml" and name.startswith("wayland-"):
            for i, notice in enumerate(ET.parse(path).findall("./copyright")):
                texts[f"{relative.as_posix()} (copyright {i+1})"] = "".join(notice.itertext()).strip()
        elif name == "khronos_api" and path.suffix == ".xml":
            contents = path.read_text(encoding="utf-8")
            for i, match in enumerate(re.finditer(r"<!--(.*?)-->|<comment>(.*?)</comment>", contents, re.S)):
                value = match.group(1) or match.group(2) or ""
                if "copyright" in value.lower():
                    texts[f"{relative.as_posix()} (notice {i+1})"] = value.strip()
        elif name == "khronos_api" and path.suffix == ".idl":
            header = re.match(r"(?:[ \t]*//[^\n]*\n|\s*\n)+", path.read_text(encoding="utf-8"))
            if header and "copyright" in header[0].lower():
                texts[f"{relative.as_posix()} (license header)"] = header[0].strip()
        else:
            legal = LICENSE_NAME.match(path.name) and path.suffix.lower() not in {".rs", ".json", ".toml"}
            license_dir = any(parent.upper() in {"LICENSES", "LICENCES"} for parent in relative.parts[:-1])
            font_text = name == "epaint_default_fonts" and relative.parts[0] == "fonts" and path.suffix == ".txt"
            authors_file = path.name == "AUTHORS" and name == "r-efi"
            declared = package["license_file"] == relative.as_posix()
            if not (legal or license_dir or font_text or authors_file or declared):
                continue
            texts[relative.as_posix()] = path.read_text(encoding="utf-8-sig")
            primary = primary or len(relative.parts) == 1 or declared
    extras = list(supplement["additional"].get(f"{name}-{package['version']}", []))
    if not primary:
        vcs = json.loads((root / ".cargo_vcs_info.json").read_text(encoding="utf-8"))["git"]["sha1"]
        key = f"{name}-{package['version']}" if name == "dispatch" else vcs
        if key not in supplement["revisions"]:
            raise ValueError(f"Review the original license for {name} {package['version']} at {vcs}")
        extras.extend(supplement["revisions"][key])
    for item in extras:
        text = supplement["texts"][item["text"]]
        if digest(text) != item["text"]:
            raise ValueError(f"Damaged supplemental notice: {item['source']}")
        texts[item["source"]] = text
    return texts


def generate():
    result = subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked", "--offline"],
                            cwd=ROOT, check=True, stdout=subprocess.PIPE)
    packages = sorted(json.loads(result.stdout)["packages"], key=lambda p: (p["name"], p["version"]))
    supplement = json.loads(SUPPLEMENT.read_text(encoding="utf-8"))
    index = ["SilverCraft third-party notices", "", "All registry packages in the locked Cargo graph, including build tools and platform-specific dependencies. The index identifies the source of each text. Identical texts appear once.", ""]
    documents = {}
    for package in packages:
        if package["source"] is None:
            continue
        name, version = package["name"], package["version"]
        index.extend([f"{name} {version}", f"  Crate: https://crates.io/crates/{name}/{version}",
                      f"  Declared license: {package['license'] or package['license_file']}"])
        if name == "dispatch":
            index.append("  The crate names Steven Sheldon as author and declares MIT. The SPDX text below is a reference copy. The published crate and its recorded source revision omit a standalone license file.")
        for source, text in sorted(package_notices(package, supplement).items()):
            key = digest(text)
            documents[key] = text
            index.append(f"  {source} -> {key[:16]}")
        index.append("")
    if len(documents) != len({key[:16] for key in documents}):
        raise ValueError("Notice ID collision")
    index.append("License and attribution texts")
    for key, text in sorted(documents.items()):
        index.extend(["", f"===== {key[:16]} =====", text.rstrip("\n")])
    return "\n".join(index) + "\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="compare the report with the checked-in bytes")
    args = parser.parse_args()
    data = generate().encode("utf-8")
    if args.check:
        if data != REPORT.read_bytes():
            raise SystemExit("The third-party notice report is out of date.")
    else:
        REPORT.write_bytes(data)
