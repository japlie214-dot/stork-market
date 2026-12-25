"""The process as the app starts it: nothing but protocol lines on stdout."""

import json
import os
import subprocess
import sys
from pathlib import Path

import pytest

from rustbar_edgar.__main__ import main

NOISY = """
import os, subprocess, sys
from rustbar_edgar import __main__, registry
from rustbar_edgar.registry import method

load = registry.load_methods

def noisy_load():
    @method("noisy", title="Noisy", cache=0)
    def noisy(ctx):
        print("a library print")
        os.write(1, b"a native write\\n")
        subprocess.run([sys.executable, "-c", "print('a child process')"], check=True)
        try:
            input("a prompt: ")
        except EOFError:
            print("no input for prompts")
        return {"ok": True}
    return load()

registry.load_methods = noisy_load
status = __main__.main(sys.argv[1:])
os._exit(status)
"""


def run(tmp_path: Path, args: list[str], stdin: str = "") -> subprocess.CompletedProcess:
    env = {**os.environ, "RUSTBAR_EDGAR_DIR": str(tmp_path), "PYTHONIOENCODING": "utf-8"}
    env.pop("EDGAR_IDENTITY", None)
    return subprocess.run(
        [sys.executable, *args], input=stdin, env=env, capture_output=True,
        encoding="utf-8", timeout=600,
    )


def test_stdout_carries_only_protocol_lines(tmp_path):
    requests = '{"id":1,"method":"noisy"}\nrubbish\n{"id":2,"method":"hello"}\n'
    done = run(tmp_path, ["-c", NOISY, "serve"], requests)
    assert done.returncode == 0, done.stderr
    messages = [json.loads(line) for line in done.stdout.splitlines()]
    assert {m["id"] for m in messages} == {1, 2, None}
    assert next(m for m in messages if m["id"] == 1)["result"] == {"ok": True}
    for noise in ("a library print", "a native write", "a child process", "no input for prompts"):
        assert noise in done.stderr


def test_call(tmp_path):
    done = run(tmp_path, ["-m", "rustbar_edgar", "call", "forms", "query=13F-HR", "--compact"])
    assert done.returncode == 0, done.stderr
    assert json.loads(done.stdout)["rows"][0]["values"][0] == "13F-HR"


def test_call_reports_errors_on_stderr(tmp_path):
    done = run(tmp_path, ["-m", "rustbar_edgar", "call", "filing", "accession=nope"])
    assert done.returncode == 1 and done.stdout == ""
    error = json.loads(done.stderr.strip().splitlines()[-1])["error"]
    assert error["kind"] == "bad_request"


def test_usage():
    with pytest.raises(SystemExit):
        main([])
