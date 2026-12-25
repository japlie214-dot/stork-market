"""``python -m rustbar_edgar serve`` and ``python -m rustbar_edgar call``."""

from __future__ import annotations

import argparse
import json
import logging
import os
import sys
import threading
from typing import BinaryIO


def isolate_stdio() -> tuple[BinaryIO, BinaryIO]:
    """Keep the real stdin and stdout for the protocol.

    Afterwards descriptor 1 is stderr and descriptor 0 is empty, so a ``print``
    in a library, a native extension or a child process cannot write into the
    protocol, and a prompt cannot swallow a request.
    """
    nowhere = os.open(os.devnull, os.O_RDWR)
    for number in (0, 1, 2):
        try:
            os.fstat(number)
        except OSError:
            os.dup2(nowhere, number)
    sys.stdout.flush() if sys.stdout else None
    requests = os.fdopen(os.dup(0), "rb")
    answers = os.fdopen(os.dup(1), "wb")
    os.dup2(2, 1)
    os.dup2(nowhere, 0)
    if sys.stderr is None:
        sys.stderr = open(2, "w", encoding="utf-8", errors="replace", closefd=False)
    elif hasattr(sys.stderr, "reconfigure"):
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")
    sys.stdout = sys.stderr
    sys.stdin = open(os.devnull, encoding="utf-8")
    return requests, answers


def _warm_up(ready: threading.Event) -> None:
    """Import the heavy modules on one thread, so requests do not race to do it."""
    try:
        import edgar.entity  # noqa: F401
        import edgar.xbrl  # noqa: F401
    except Exception:
        logging.getLogger("rustbar_edgar").exception("edgartools did not import")
    finally:
        ready.set()


def serve(requests: BinaryIO, answers: BinaryIO) -> int:
    from rustbar_edgar import cache, registry
    from rustbar_edgar.server import Server

    registry.load_methods()
    ready = threading.Event()
    threading.Thread(target=_warm_up, args=(ready,), name="warm-up", daemon=True).start()

    def write(line: bytes) -> None:
        try:
            answers.write(line)
            answers.flush()
        except (OSError, ValueError):
            os._exit(0)  # The app is gone.

    results = cache.default_cache()
    try:
        Server(write, results, ready=ready).serve(iter(requests.readline, b""))
    except KeyboardInterrupt:
        pass
    results.close()
    return 0


def _parse_pairs(pairs: list[str], raw: str | None) -> dict[str, object]:
    params: dict[str, object] = json.loads(raw) if raw else {}
    for pair in pairs:
        key, separator, value = pair.partition("=")
        if not separator:
            raise ValueError(f"expected name=value, got {pair!r}")
        params[key] = value
    return params


def call(arguments: argparse.Namespace, answers: BinaryIO) -> int:
    from rustbar_edgar import cache, registry
    from rustbar_edgar.context import Context
    from rustbar_edgar.errors import bad_request, classify

    registry.load_methods()

    def progress(done: int, total: int | None, note: str) -> None:
        print(f"{done}/{total if total is not None else '?'} {note}", file=sys.stderr)

    results = cache.default_cache()
    try:
        try:
            params = _parse_pairs(arguments.params, arguments.json)
        except ValueError as exc:
            raise bad_request(str(exc)) from exc
        result = registry.call(arguments.method, params, Context(results, progress))
    except Exception as exc:
        error = classify(exc)
        if error.kind == "internal":
            logging.getLogger("rustbar_edgar").exception("%s failed", arguments.method)
        print(json.dumps({"ok": False, "error": error.to_dict()}), file=sys.stderr)
        return 1
    finally:
        results.close()
    text = json.dumps(
        result, ensure_ascii=False, allow_nan=False, indent=None if arguments.compact else 1
    )
    answers.write(text.encode("utf-8", errors="replace") + b"\n")
    answers.flush()
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="rustbar_edgar", description="Cleaned SEC EDGAR data.")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("serve", help="answer JSON requests on stdin")
    once = commands.add_parser("call", help="run one method: call financials company=AAPL")
    once.add_argument("method")
    once.add_argument("params", nargs="*", metavar="name=value")
    once.add_argument("--json", help="parameters as one JSON object")
    once.add_argument("--compact", action="store_true", help="one line of output")
    arguments = parser.parse_args(argv)

    requests, answers = isolate_stdio()
    logging.basicConfig(
        stream=sys.stderr, level=logging.WARNING, format="%(levelname)s %(name)s: %(message)s"
    )
    if arguments.command == "serve":
        code = serve(requests, answers)
    else:
        code = call(arguments, answers)
    sys.stderr.flush()
    return code


if __name__ == "__main__":
    status = main()
    # Request threads still blocked on the network must not keep the process alive.
    os._exit(status)
