"""Offline installer integration tests with real tar and checksum tools."""
import hashlib
import importlib.util
import io
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("formula", ROOT / "scripts/homebrew-formula.py")
formula = importlib.util.module_from_spec(spec)
spec.loader.exec_module(formula)


class DistributionTest(unittest.TestCase):
    def install_release(self, platform, corrupt=False, duplicate=False, latest=False):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            tools = work / "tools"
            tools.mkdir()
            home = work / "home"
            destination = home / ".local/bin/bluevia"
            destination.parent.mkdir(parents=True)
            destination.write_text("existing installation")
            target = {"Darwin/arm64": "aarch64-apple-darwin",
                      "Linux/x86_64": "x86_64-unknown-linux-gnu",
                      "Linux/aarch64": "aarch64-unknown-linux-gnu"}.get(platform, "unsupported")
            name = f"bluevia-0.1.0-{target}"
            archive = work / f"{name}.tar.gz"
            binary = b"#!/bin/sh\necho fixture\n"
            with tarfile.open(archive, "w:gz") as output:
                info = tarfile.TarInfo(f"{name}/bluevia")
                info.size = len(binary)
                info.mode = 0o755
                output.addfile(info, io.BytesIO(binary))
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            line = f"{digest}  {archive.name}\n"
            (work / "SHA256SUMS").write_text(line * (2 if duplicate else 1))
            if corrupt:
                archive.write_bytes(b"corrupt")
            system, machine = platform.split("/")
            (tools / "uname").write_text(
                f'#!/bin/sh\ncase "$1" in -s) echo {system};; -m) echo {machine};; esac\n')
            (tools / "curl").write_text('''#!/bin/sh
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o) out=$2; shift 2;;
    -w) shift 2;;
    https://*) url=$1; shift;;
    --proto|--tlsv1.2) shift 2;;
    *) shift;;
  esac
done
case "$url" in
  */latest) printf 'https://github.com/leue21/bluevia/releases/tag/v0.1.0';;
  *) cp "$FIXTURES/${url##*/}" "$out";;
esac
''')
            for tool in tools.iterdir():
                tool.chmod(0o755)
            result = subprocess.run(
                ["sh", str(ROOT / "install.sh")] + ([] if latest else ["v0.1.0"]),
                env={**os.environ, "HOME": str(home), "PATH": f"{tools}:{os.environ['PATH']}",
                     "FIXTURES": str(work)}, capture_output=True, text=True)
            if corrupt or duplicate or target == "unsupported":
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertEqual(destination.read_text(), "existing installation")
            else:
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(destination.read_bytes(), binary)
                self.assertTrue(os.access(destination, os.X_OK))

    def test_supported_platforms(self):
        for platform in ("Darwin/arm64", "Linux/x86_64", "Linux/aarch64"):
            with self.subTest(platform=platform):
                self.install_release(platform)

    def test_latest(self):
        self.install_release("Darwin/arm64", latest=True)

    def test_bad_checksum_preserves_existing_install(self):
        self.install_release("Linux/x86_64", corrupt=True)

    def test_duplicate_checksum_rejected(self):
        self.install_release("Linux/aarch64", duplicate=True)

    def test_unsupported_platform(self):
        self.install_release("Darwin/x86_64")

    def test_formula_requires_all_release_artifacts(self):
        with self.assertRaises(KeyError):
            formula.generate("0.1.0", "")
        with self.assertRaises(ValueError):
            formula.generate('0.1.0"', "")

    def test_formula_and_cask_select_their_own_artifacts(self):
        targets = ("aarch64-apple-darwin", "x86_64-unknown-linux-gnu",
                   "aarch64-unknown-linux-gnu")
        manifest = "".join(f"{str(index) * 64}  bluevia-0.2.0-{target}.tar.gz\n"
                           for index, target in enumerate(targets, 1))
        manifest += f"{'a' * 64}  BlueBud-0.2.0-aarch64-apple-darwin.zip\n"
        cli = formula.generate("0.2.0", manifest)
        cask = formula.generate_cask("0.2.0", manifest)
        self.assertIn('sha256 "' + "a" * 64 + '"', cask)
        self.assertNotIn("a" * 64, cli)
        for index in range(1, 4):
            self.assertIn(str(index) * 64, cli)
            self.assertNotIn(str(index) * 64, cask)

    def test_cask_rejects_missing_invalid_and_duplicate_checksums(self):
        filename = "BlueBud-0.2.0-aarch64-apple-darwin.zip"
        line = f"{'a' * 64}  {filename}\n"
        with self.assertRaises(KeyError):
            formula.generate_cask("0.2.0", "")
        for manifest in (line * 2, f"invalid  {filename}\n"):
            with self.subTest(manifest=manifest), self.assertRaises(ValueError):
                formula.generate_cask("0.2.0", manifest)
        with self.assertRaises(ValueError):
            formula.generate_cask('0.2.0"', line)


if __name__ == "__main__":
    unittest.main()
