#!/usr/bin/env python3
"""Validate public device records and rebuild the matrix and runtime catalog."""

import argparse
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEVICES = ROOT / "devices"
FEATURES = {
    "battery": "Battery", "charging": "Charging", "noise_cancellation": "ANC",
    "transparency": "Transparency", "volume": "Volume", "shared_audio": "Shared audio",
}
RESULTS = {"works": "Yes", "does_not_work": "No", "not_tested": "—"}
PRIVATE = re.compile(r"(?i)(?:[0-9a-f]{2}[:-]){5}[0-9a-f]{2}|[0-9a-f]{12}|\b(?:serial|uuid|hostname|address|token)\b")
NAME = r"^[A-Za-z0-9][A-Za-z0-9 .+()_-]{0,63}$"


def obj(fields):
    return {"type": "object", "properties": fields, "required": list(fields), "additionalProperties": False}


def choice(*values):
    return {"type": "string", "enum": list(values)}


TEST = obj({
    "platform": choice("macos", "linux"),
    "transport": choice("ble", "classic"),
    "firmware": {"type": ["string", "null"], "pattern": r"^[A-Za-z0-9._-]{1,24}$"},
    "driver": choice("sony", "opo", "soundcore", "headset", "battery_service", "unknown"),
    "status": choice("hardware-tested", "community-reported", "experimental"),
    "features": obj({name: choice(*RESULTS) for name in FEATURES}),
    "evidence": {"type": "string", "pattern": r"^(README\.md|docs/protocols\.md|CHANGELOG\.md|https://github\.com/leue21/bluevia/issues/[1-9][0-9]*)$"},
})
SCHEMA = {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    **obj({
        "manufacturer": {"type": ["string", "null"], "pattern": NAME},
        "model": {"type": "string", "pattern": NAME},
        "tests": {"type": "array", "minItems": 1, "items": TEST},
    }),
}


def validate(value, schema=SCHEMA, path="record"):
    """Check the small schema vocabulary used above without a package install."""
    kind = schema["type"]
    if isinstance(kind, list):
        if value is None and "null" in kind:
            return
        kind = "string"
    if kind == "object":
        if not isinstance(value, dict) or set(value) != set(schema["properties"]):
            raise ValueError(f"{path}: expected exactly {schema['required']}")
        for field, sub in schema["properties"].items():
            validate(value[field], sub, f"{path}.{field}")
    elif kind == "array":
        if not isinstance(value, list) or len(value) < schema["minItems"]:
            raise ValueError(f"{path}: missing tests")
        for index, item in enumerate(value):
            validate(item, schema["items"], f"{path}[{index}]")
    elif kind == "string":
        if not isinstance(value, str) or value != value.strip():
            raise ValueError(f"{path}: invalid string")
        if "enum" in schema and value not in schema["enum"]:
            raise ValueError(f"{path}: expected one of {schema['enum']}")
        if "pattern" in schema and not re.fullmatch(schema["pattern"], value):
            raise ValueError(f"{path}: invalid format")
        if PRIVATE.search(value):
            raise ValueError(f"{path}: possible private identifier")
    else:
        raise ValueError(f"unsupported schema type {kind}")


def catalog(directory=DEVICES):
    index = {}
    for file in sorted(directory.glob("*/*.json")):
        record = json.loads(file.read_text(encoding="utf-8"))
        validate(record, path=str(file))
        model = record["model"]
        manufacturer = record["manufacturer"]
        names = {model.lower()}
        if manufacturer:
            names.add(f"{manufacturer} {model}".lower())
        if names.intersection(index):
            raise ValueError(f"{file}: duplicate or ambiguous model")
        seen = set()
        for test in record["tests"]:
            key = (test["platform"], test["transport"], test["firmware"])
            if key in seen:
                raise ValueError(f"{file}: duplicate test for {key}")
            if test["status"] == "community-reported" and not test["evidence"].startswith("https://"):
                raise ValueError(f"{file}: community reports require a public issue")
            seen.add(key)
        for name in names:
            index[name] = record
    if not index:
        raise ValueError("No device records")
    return dict(sorted(index.items()))


def experimental_profiles(path=DEVICES / "opo-experimental.json"):
    profiles = json.loads(path.read_text(encoding="utf-8"))
    names = {"oppo enco air4", "oneplus nord buds 4"}
    products = {"069010", "067014"}
    for profile in profiles:
        if set(profile) != {"name", "product", "anc"}:
            raise ValueError("Unexpected profile fields")
        name, product, anc = profile["name"], profile["product"], profile["anc"]
        validate(name, {"type": "string", "pattern": NAME})
        if not name.startswith(("OnePlus ", "OPPO ")) or not re.fullmatch("[0-9A-F]{6}", product):
            raise ValueError("Invalid OPO name or product")
        if name.lower() in names or product in products:
            raise ValueError("Duplicate OPO name or product")
        if type(anc) is not int or anc not in (1, 2):
            raise ValueError("Invalid ANC mask")
        names.add(name.lower())
        products.add(product)
    return profiles


def soundcore_profiles(path=DEVICES / "soundcore-profiles.json"):
    profiles = json.loads(path.read_text(encoding="utf-8"))
    seen = set()
    for profile in profiles:
        if (not isinstance(profile, dict) or profile.keys() != {"names", "control"}
                or not profile["names"] or not isinstance(profile["control"], bool)):
            raise ValueError("Expected a Soundcore name with optional aliases, and whether it takes changes")
        for name in profile["names"]:
            validate(name, {"type": "string", "pattern": NAME})
            if not name.startswith("Soundcore ") or name.lower() in seen:
                raise ValueError("Invalid or duplicate Soundcore name")
            seen.add(name.lower())
    return profiles


def experimental_soundcore_names():
    return [profile["names"][0] for profile in soundcore_profiles() if not profile["control"]]


def rust_profiles(profiles):
    lines = ["// Generated by make compatibility. Edit devices/opo-experimental.json.",
             "use super::{DeviceProfile, NoiseProfile};", "pub const EXPERIMENTAL_PROFILES: &[DeviceProfile] = &["]
    for profile in profiles:
        lines.extend(["    DeviceProfile {", f'        name: "{profile["name"]}",',
                      f'        product_id: 0x{profile["product"]},',
                      f'        noise: NoiseProfile::ReadOnlyAnc{profile["anc"]},', "    },"])
    return "\n".join(lines + ["];", ""])


def matrix(index):
    columns = ["Device", "Platform", "Link", "Firmware", "Driver", *FEATURES.values(), "Evidence"]
    lines = ["# Device compatibility", "", "Generated from [device records](../devices). [Report a device](../CONTRIBUTING.md).",
             "", "Yes = works, No = tested and failed, — = not tested. Unknown firmware is listed as unknown.",
             "Results apply to the listed platform and tested setup. Shared audio and volume are BlueBud features.",
             "", "| " + " | ".join(columns) + " |", "| " + " | ".join(["---"] * len(columns)) + " |"]
    for key, record in index.items():
        if key != record["model"].lower():
            continue
        label = " ".join(filter(None, [record["manufacturer"], record["model"]]))
        for test in record["tests"]:
            evidence = test["evidence"]
            if not evidence.startswith("https://"):
                evidence = "../" + evidence
            row = [label, test["platform"], test["transport"], test["firmware"] or "unknown", test["driver"],
                   *(RESULTS[test["features"][name]] for name in FEATURES),
                   f"[{test['status']}]({evidence})"]
            lines.append("| " + " | ".join(row) + " |")
    lines.extend(["", "## Experimental read-only profiles", "",
                  "These models have [OPO battery and noise-status support](protocols.md#experimental-opo-profiles) "
                  "from version 0.5.0. Hardware verification is pending. No ANC or EQ changes are enabled.", ""])
    lines.extend(f'- {profile["name"]}' for profile in experimental_profiles())
    lines.extend(["", "These [Soundcore profiles](protocols.md#experimental-soundcore-profiles) add experimental "
                  "noise status. Battery results above apply independently.", ""])
    lines.extend(f"- {name}" for name in experimental_soundcore_names())
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    index = catalog()
    profiles = experimental_profiles()
    for profile in profiles:
        manufacturer, model = profile["name"].split(" ", 1)
        index.setdefault(profile["name"].lower(), {"manufacturer": manufacturer, "model": model, "tests": []})
    names = ["// Generated by make compatibility. Edit devices/soundcore-profiles.json.",
             "/// Bluetooth names, and whether the model takes noise-mode changes.",
             "pub(super) const MODELS: &[(&str, bool)] = &["]
    for profile in soundcore_profiles():
        group = profile["names"]
        manufacturer, model = group[0].split(" ", 1)
        record = index.setdefault(group[0].lower(), {"manufacturer": manufacturer, "model": model, "tests": []})
        for name in group:
            index.setdefault(name.lower(), record)
            names.append(f'    ("{name}", {json.dumps(profile["control"])}),')
    files = {
        ROOT / "crates/bluevia-device/src/drivers/soundcore/models.rs": "\n".join(names + ["];", ""]),
        ROOT / "crates/bluevia-opo/src/experimental.rs": rust_profiles(profiles),
        DEVICES / "schema.json": json.dumps(SCHEMA, indent=2) + "\n",
        DEVICES / "index.json": json.dumps(index, sort_keys=True, indent=2) + "\n",
        ROOT / "docs/compatibility.md": matrix(index),
    }
    for file, content in files.items():
        if args.check:
            if not file.exists() or file.read_text(encoding="utf-8") != content:
                raise SystemExit(f"Stale {file.name}. Run make compatibility")
        else:
            file.write_text(content, encoding="utf-8")


if __name__ == "__main__":
    main()
