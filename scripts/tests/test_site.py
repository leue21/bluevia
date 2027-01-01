from pathlib import Path
import re
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import build_site
from compatibility import DEVICES, FEATURES


class SiteTests(unittest.TestCase):
    def test_static_page(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            build_site.build(output)
            page = (output / "index.html").read_text(encoding="utf-8")
            self.assertNotIn("{{", page)
            for link in re.findall(r'(?:src|href)="([^"]+)"', page):
                if link.startswith("#"):
                    self.assertIn(f'id="{link[1:]}"', page)
                elif not link.startswith("https://"):
                    self.assertTrue((output / link).exists(), link)
            self.assertTrue((output / "social.jpg").is_file())
            self.assertNotIn("<li>Soundcore Life Q30</li>", page)
            self.assertIn('data-model="Soundcore Life Q30"', page)
            self.assertIn("<li>Soundcore Life Q20+</li>", page)
            self.assertIn("<li>OPPO Enco Air4 Pro</li>", page)
            self.assertNotIn('data-model="OPPO Enco Air4 Pro"', page)

    def test_one_searchable_row_per_test(self):
        import json
        records = [json.loads(path.read_text()) for path in DEVICES.glob("*/*.json")]
        rows = list(build_site.device_rows(build_site.catalog()))
        self.assertEqual(len(rows), sum(len(record["tests"]) for record in records))
        for row in rows:
            self.assertIn("data-model=", row)
            self.assertIn('href="https://github.com/leue21/bluevia/', row)
            for label in FEATURES.values():
                self.assertIn(f'data-label="{label}"', row)
