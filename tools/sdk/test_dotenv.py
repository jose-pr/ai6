"""Tests that the three readers of a repository-root .env agree: python3 -m unittest discover tools/sdk.

crates.py's read_dotenv, bootstrap.sh and bootstrap.ps1 each run every case of dotenv_vectors.txt,
with LF and with CRLF line endings. A reader whose tool is not on this machine is skipped.
"""

import contextlib
import io
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from typing import NamedTuple

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import crates  # noqa: E402


class Case(NamedTuple):
    name: str
    env: dict[str, str]
    lines: list[str]
    results: list[str]
    warnings: list[str]
    secrets: list[str]


def read_vectors() -> list[Case]:
    cases: list[Case] = []
    for raw in (HERE / "dotenv_vectors.txt").read_text(encoding="utf-8").splitlines():
        if raw.startswith("=== "):
            cases.append(Case(raw[4:], {}, [], [], [], []))
        elif raw.startswith("#") or not raw.strip():
            continue
        elif raw.startswith("env "):
            key, _, value = raw[4:].partition("=")
            cases[-1].env[key] = value
        elif raw == "|" or raw.startswith("| "):
            cases[-1].lines.append(raw[2:])
        elif raw.startswith("> "):
            cases[-1].results.append(raw[2:])
        elif raw.startswith("! "):
            cases[-1].warnings.append(raw[2:])
        elif raw.startswith("x "):
            cases[-1].secrets.append(raw[2:])
        else:
            raise ValueError(f"dotenv_vectors.txt: cannot read {raw!r}")
    return cases


def run_python(case: Case, path: Path) -> tuple[list[str], str]:
    environ = dict(case.env)
    err = io.StringIO()
    with contextlib.redirect_stderr(err):
        crates.load_dotenv(path, environ)
    return [f"{key}={environ[key]}" for key in crates.DOTENV_KEYS if environ.get(key)], err.getvalue()


def clean_env(case: Case) -> dict[str, str]:
    """Only what a shell needs to start, and the case's own variables."""
    env = {key: os.environ[key] for key in ("PATH", "SystemRoot", "SYSTEMROOT", "TEMP", "TMP") if key in os.environ}
    env.update(case.env)
    return env


def run_command(command: list[str], case: Case) -> tuple[list[str], str]:
    done = subprocess.run(command, env=clean_env(case), capture_output=True, text=True, check=False)
    if done.returncode:
        raise AssertionError(f"{command} exited {done.returncode}: {done.stderr}")
    return done.stdout.splitlines(), done.stderr


def run_sh(case: Case, path: Path) -> tuple[list[str], str]:
    return run_command(["sh", str(HERE / "bootstrap.sh"), "--dotenv", str(path), "--print-dotenv"], case)


def run_pwsh(case: Case, path: Path) -> tuple[list[str], str]:
    command = [
        "pwsh", "-NoProfile", "-NonInteractive", "-File", str(HERE / "bootstrap.ps1"),
        "--dotenv", str(path), "--print-dotenv",
    ]  # fmt: skip
    return run_command(command, case)


READERS = {
    "python": (run_python, "python3"),
    "sh": (run_sh, "sh"),
    "pwsh": (run_pwsh, "pwsh"),
}


def make_test(reader: str, case: Case, newline: str):
    run, tool = READERS[reader]

    def test(self: unittest.TestCase) -> None:
        if not shutil.which(tool) and reader != "python":
            self.skipTest(f"no {tool}")
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "dotenv"
            path.write_bytes((newline.join(case.lines) + newline).encode("utf-8"))
            results, stderr = run(case, path)
        self.assertEqual(results, case.results)
        said = [line for line in stderr.splitlines() if ".env: " in line]
        self.assertEqual(len(said), len(case.warnings), stderr)
        for warning, line in zip(case.warnings, said):
            self.assertIn(warning, line)
        for secret in case.secrets:
            self.assertNotIn(secret, stderr)
            self.assertNotIn(secret, "\n".join(results))

    return test


class Dotenv(unittest.TestCase):
    def test_the_vectors_are_read(self):
        self.assertGreaterEqual(len(read_vectors()), 10)

    def test_a_missing_file_changes_nothing(self):
        environ = {"AI6_SDK_HOME": "/keep"}
        crates.load_dotenv(Path(tempfile.gettempdir()) / "no-such-dotenv-file", environ)
        self.assertEqual(environ, {"AI6_SDK_HOME": "/keep"})


for _reader in READERS:
    for _case in read_vectors():
        for _label, _newline in (("lf", "\n"), ("crlf", "\r\n")):
            _name = "test_" + _reader + "_" + _label + "_" + "".join(c if c.isalnum() else "_" for c in _case.name)
            setattr(Dotenv, _name, make_test(_reader, _case, _newline))


if __name__ == "__main__":
    unittest.main()
