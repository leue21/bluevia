"""Build a self-contained GitHub Pages site from the validated hardware catalog."""
from html import escape
from pathlib import Path
from shutil import copyfile

from compatibility import FEATURES, RESULTS, ROOT, catalog, experimental_profiles, experimental_soundcore_names

REPO = "https://github.com/leue21/bluevia"
BASE = "https://leue21.github.io/bluevia/"
SITE = ROOT / "website"
ASSETS = {
    "icon.png": SITE / "icon.png",
    "menu.png": ROOT / "docs/screenshots/bluebud-shared-audio.png",
    "social.jpg": ROOT / "docs/screenshots/bluebud-social.jpg",
    "style.css": SITE / "style.css",
    "search.js": SITE / "search.js",
}


def device_rows(index):
    records = [record for key, record in index.items() if key == record["model"].lower()]
    for record in sorted(records, key=lambda item: (item["manufacturer"] or item["model"]).lower()):
        name = " ".join(filter(None, [record["manufacturer"], record["model"]]))
        for test in record["tests"]:
            source = test["evidence"]
            if not source.startswith("https://"):
                source = f"{REPO}/blob/main/{source}"
            platform = {"macos": "macOS", "linux": "Linux"}[test["platform"]]
            link = {"classic": "Classic", "ble": "BLE"}[test["transport"]]
            firmware = test["firmware"] or "unknown"
            status = test["status"].replace("-", " ").capitalize()
            cells = []
            for key, label in FEATURES.items():
                result = test["features"][key]
                text = RESULTS[result] if result != "not_tested" else "Untested"
                cells.append(f'<td data-label="{label}" class="{result}">{text}</td>')
            yield (
                f'<tr data-model="{escape(name)}"><th scope="row">{escape(name)}'
                f'<small>{platform} · {link} · Firmware {escape(firmware)}</small></th>'
                + "".join(cells)
                + f'<td data-label="Evidence"><a href="{escape(source)}">{status}</a></td></tr>'
            )


def build(output):
    output.mkdir(parents=True, exist_ok=True)
    html = (SITE / "index.html").read_text(encoding="utf-8")
    tokens = {
        "rows": "\n".join(device_rows(catalog())),
        "experimental": "".join(f'<li>{escape(p["name"])}</li>' for p in experimental_profiles())
                        + "".join(f"<li>{escape(name)}</li>" for name in experimental_soundcore_names()),
        "headers": "".join(f'<th scope="col">{name}</th>' for name in FEATURES.values()),
        "options": "".join(f'<option value="{i}">{label}</option>' for i, label in enumerate(FEATURES.values(), 1)),
        "repo": REPO,
        "base": BASE,
    }
    for key, value in tokens.items():
        html = html.replace("{{" + key + "}}", value)
    (output / "index.html").write_text(html, encoding="utf-8")
    for name, path in ASSETS.items():
        copyfile(path, output / name)


if __name__ == "__main__":
    build(ROOT / "target/site")
