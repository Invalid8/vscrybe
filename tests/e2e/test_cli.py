import os
import re
import subprocess
from pathlib import Path

from .conftest import FIXTURES, VN


def transcribe(tmp_path: Path, *args: str) -> subprocess.CompletedProcess:
    env = {**os.environ, "XDG_DATA_HOME": str(tmp_path / "data"), "XDG_STATE_HOME": str(tmp_path / "state")}
    return subprocess.run([VN, "transcribe", *args], env=env, capture_output=True, text=True, timeout=600, check=True)


def test_formats_and_out_dir(tmp_path: Path):
    notes = tmp_path / "notes" / "monday"
    notes.mkdir(parents=True)
    (notes / "jfk.opus").write_bytes((FIXTURES / "jfk.opus").read_bytes())
    out = tmp_path / "out"

    transcribe(tmp_path, str(tmp_path / "notes"), "--format", "srt", "--out-dir", str(out))
    srt = (out / "monday" / "jfk.srt").read_text()
    assert re.match(r"1\n00:00:\d\d,\d{3} --> 00:00:\d\d,\d{3}\nAnd so my fellow Americans", srt)
    assert not (notes / "jfk.srt").exists()

    transcribe(tmp_path, str(notes / "jfk.opus"), "--format", "vtt")
    assert re.match(r"WEBVTT\n\n00:00:\d\d\.\d{3} --> 00:00:\d\d\.\d{3}\n", (notes / "jfk.vtt").read_text())

    skipped = transcribe(tmp_path, str(tmp_path / "notes"), "--format", "srt", "--out-dir", str(out))
    assert "skip" in skipped.stderr
