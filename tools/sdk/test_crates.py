"""Tests for the package patches in crates.py: python3 -m unittest discover tools/sdk."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import crates  # noqa: E402


def sample_crate() -> tuple[dict[str, bytes], dict[str, bytes], bytes]:
    lib = bytes(range(256)) * 40 + b"!<arch>\n"
    return {"build.rs": crates.WINDOWS_BUILD.encode()}, {"lib/windows.0.52.0.lib": lib}, lib


class WindowsMsvcPatch(unittest.TestCase):
    def test_patched_names(self):
        for name in ("windows_aarch64_msvc", "windows_x86_64_msvc", "windows_i686_msvc"):
            self.assertIs(crates.PATCHES[name], crates.patch_windows_msvc)

    def test_hex_text_round_trips_through_the_build_script(self):
        rustc = shutil.which("rustc")
        if not rustc:
            self.skipTest("no rustc")
        kept, refused, lib = sample_crate()
        crates.patch_windows_msvc("windows_x86_64_msvc-0.52.6", kept, refused)
        self.assertEqual(refused, {})
        hex_lines = kept["lib/windows.0.52.0.lib.hex"].decode().split("\n")
        self.assertTrue(all(len(line) <= 128 for line in hex_lines))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "pkg" / "lib").mkdir(parents=True)
            (root / "pkg" / "lib" / "windows.0.52.0.lib.hex").write_bytes(kept["lib/windows.0.52.0.lib.hex"])
            (root / "out").mkdir()
            (root / "build.rs").write_bytes(kept["build.rs"])
            exe = root / ("build" + (".exe" if os.name == "nt" else ""))
            subprocess.run([rustc, "--edition", "2021", "-o", str(exe), str(root / "build.rs")], check=True)
            env = {**os.environ, "CARGO_MANIFEST_DIR": str(root / "pkg"), "OUT_DIR": str(root / "out")}
            said = subprocess.run([str(exe)], env=env, check=True, capture_output=True, text=True).stdout
            self.assertEqual((root / "out" / "windows.0.52.0.lib").read_bytes(), lib)
            self.assertIn(f"cargo:rustc-link-search=native={root / 'out'}", said)

    def test_refuses_a_build_script_of_another_shape(self):
        kept, refused, _ = sample_crate()
        kept["build.rs"] = b'fn main() { println!("cargo:rustc-link-lib=windows"); }\n'
        with self.assertRaises(crates.Problem):
            crates.patch_windows_msvc("windows_x86_64_msvc-0.52.6", kept, refused)

    def test_a_crate_with_no_refused_library_is_left_alone(self):
        kept, _, _ = sample_crate()
        before = dict(kept)
        crates.patch_windows_msvc("windows_x86_64_msvc-0.52.6", kept, {})
        self.assertEqual(kept, before)


KEY = b"-----BEGIN PRIVATE KEY-----\n" + b"MC4CAQAwBQYDK2VwBCIEIBftnHPp22SewYmmEoMcX8VwI4IHwaqd+9LFPj/15eqF\n" * 2 + b"-----END PRIVATE KEY-----\n"
CERT = b"-----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgIUQ\n-----END CERTIFICATE-----\n"
LIB = b"""pub fn answer() -> u32 { 42 }
pub static NOTICE: &str = include_str!("../data/notice.pem");

#[cfg(test)]
mod tests {
    #[test]
    fn reads() {
        let _ = include_bytes!("../tests/key.pem");
        let _ = include_bytes!("../data/server.key");
    }
}
"""


def make_package(root: Path, name: str, version: str) -> Path:
    files = {
        "Cargo.toml": f'[package]\nname = "{name}"\nversion = "{version}"\nedition = "2021"\n'.encode(),
        "src/lib.rs": LIB,
        "tests/key.pem": KEY,
        "data/server.key": KEY,
        "data/cert.pem": CERT,
        "data/store.p12": b"\x30\x82\x01",
        "data/notice.pem": CERT,
        "examples/demo.rs": b"fn main() {}\n",
    }
    target = root / f"{name}-{version}"
    crates.write_package(target, files, None)
    return target


class PrivateKeys(unittest.TestCase):
    def test_no_key_certificate_or_test_file_is_kept_unless_built_code_reads_it(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = make_package(Path(tmp), "demo", "1.0.0")
            kept = {p.relative_to(target).as_posix() for p in target.rglob("*") if p.is_file()}
            self.assertEqual(kept, {"Cargo.toml", "src/lib.rs", "data/notice.pem", crates.CHECKSUM})
            listed = json.loads((target / crates.CHECKSUM).read_text())["files"]
            self.assertEqual(set(listed), kept - {crates.CHECKSUM})
            for path in kept:
                self.assertNotIn(b"PRIVATE KEY", (target / path).read_bytes())

    def test_refuses_a_build_that_includes_a_private_key(self):
        files = {"src/lib.rs": b'pub static K: &str = include_str!("../k.pem");\n', "k.pem": KEY}
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(crates.Problem):
                crates.write_package(Path(tmp) / "bad-1.0.0", files, None)

    def test_cargo_builds_the_result_offline(self):
        cargo = shutil.which("cargo")
        if not cargo:
            self.skipTest("no cargo")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_package(root / "vendor", "demo", "1.0.0")
            app = root / "app"
            (app / "src").mkdir(parents=True)
            (app / ".cargo").mkdir()
            (app / "Cargo.toml").write_text(
                '[package]\nname = "app"\nversion = "0.1.0"\nedition = "2021"\n'
                '[dependencies]\ndemo = "1.0.0"\n'
            )
            (app / "src" / "main.rs").write_text("fn main() { println!(\"{}\", demo::answer()); }\n")
            vendor = (root / "vendor").as_posix()
            (app / ".cargo" / "config.toml").write_text(
                '[source.crates-io]\nreplace-with = "v"\n[source.v]\n'
                f'directory = "{vendor}"\n'
            )
            done = subprocess.run(
                [cargo, "build", "--offline", "-q"], cwd=app, capture_output=True, text=True
            )
            self.assertEqual(done.returncode, 0, done.stderr)


if __name__ == "__main__":
    unittest.main()
