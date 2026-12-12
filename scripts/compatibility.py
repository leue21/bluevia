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
    "driver": choice("sony", "opo", "headset", "battery_service", "unknown"),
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
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    index = catalog()
    files = {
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
