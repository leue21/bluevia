import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("compatibility", ROOT / "scripts/compatibility.py")
compatibility = importlib.util.module_from_spec(spec)
spec.loader.exec_module(compatibility)


class CompatibilityTests(unittest.TestCase):
    def test_soundcore_aliases_are_unique_and_brand_specific(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "names.json"
            invalid = [{"names": names, "control": False}
                       for names in ([], ["Other Q30"], ["Soundcore Q30", "Soundcore q30"])]
            for profile in [*invalid, {"names": ["Soundcore Q30"]}, ["Soundcore Q30"]]:
                path.write_text(json.dumps([profile]))
                with self.assertRaises(ValueError):
                    compatibility.soundcore_profiles(path)

    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.folder = self.root / "sony"
        self.folder.mkdir()
        self.record = json.loads((ROOT / "devices/sony/wh-1000xm5.json").read_text())

    def write(self, filename="device.json"):
        (self.folder / filename).write_text(json.dumps(self.record))

    def test_catalog_matches_short_and_full_names_but_matrix_lists_each_test_once(self):
        self.write()
        index = compatibility.catalog(self.root)
        self.assertEqual(index["wh-1000xm5"], index["sony wh-1000xm5"])
        self.assertEqual(compatibility.matrix(index).count("| Sony WH-1000XM5 |"), 1)

    def test_duplicate_model_or_conflicting_results_are_rejected(self):
        self.write()
        self.write("duplicate.json")
        with self.assertRaisesRegex(ValueError, "duplicate"):
            compatibility.catalog(self.root)
        self.record["tests"] *= 2
        self.write()
        with self.assertRaisesRegex(ValueError, "duplicate test"):
            compatibility.catalog(self.root)

    def test_multiple_firmware_versions_are_separate(self):
        another = dict(self.record["tests"][0], firmware="3.0")
        self.record["tests"].append(another)
        self.write()
        self.assertEqual(compatibility.matrix(compatibility.catalog(self.root)).count("| Sony WH-1000XM5 |"), 2)

    def test_rejects_private_ids_unknown_fields_and_invalid_results(self):
        for model in ["AA-BB-CC-DD-EE-FF", "AA:BB:CC:DD:EE:FF", "ABCDEF123456", "name@example.com"]:
            with self.assertRaises(ValueError):
                compatibility.validate(dict(self.record, model=model))
        with self.assertRaises(ValueError):
            compatibility.validate(dict(self.record, address="sensitive"))
        self.record["tests"][0]["features"]["battery"] = "maybe"
        with self.assertRaises(ValueError):
            compatibility.validate(self.record)

    def test_experimental_profiles_cannot_override_known_profiles(self):
        file = self.root / "profiles.json"
        valid = {"name": "OnePlus Example", "product": "063014", "anc": 1}
        for change in ({"name": "OPPO Enco Air4"}, {"product": "067014"},
                       {"name": "OnePlus Example"}, {"product": "063014"}, {"anc": 4}):
            other = dict(valid, name="OPPO Example", product="064010")
            other.update(change)
            file.write_text(json.dumps([valid, other]))
            with self.assertRaises(ValueError):
                compatibility.experimental_profiles(file)

    def test_community_claims_need_an_issue(self):
        self.record["tests"][0].update(status="community-reported", evidence="README.md")
        self.write()
        with self.assertRaisesRegex(ValueError, "public issue"):
            compatibility.catalog(self.root)
