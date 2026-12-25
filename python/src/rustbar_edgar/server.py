"""The stdio protocol: one JSON object a line, requests answered concurrently.

A cancelled request is answered at once with ``kind: internal`` and the message
``cancelled``; whatever its thread does later is dropped.
"""

from __future__ import annotations

import json
import logging
import threading
import time
from collections.abc import Callable, Iterable
from typing import Any

from rustbar_edgar import registry
from rustbar_edgar.cache import ResultCache
from rustbar_edgar.context import Context
from rustbar_edgar.errors import Cancelled, ServiceError, bad_request, classify

log = logging.getLogger("rustbar_edgar")

_MAX_LINE = 1 << 20
_WORKERS = 16
_WARM_UP_LIMIT = 120.0
CANCELLED = {"kind": "internal", "message": "cancelled"}


def encode(message: object) -> bytes:
    text = json.dumps(message, ensure_ascii=False, allow_nan=False, separators=(",", ":"))
    # A lone surrogate from a badly decoded filing must not stop the line.
    return text.encode("utf-8", errors="replace") + b"\n"


class Server:
    def __init__(
        self,
        write: Callable[[bytes], None],
        cache: ResultCache | None = None,
        workers: int = _WORKERS,
        ready: threading.Event | None = None,
    ) -> None:
        self._write = write
        self._cache = cache or ResultCache(None)
        #: Set once the heavy imports are done; only ``hello`` runs before that.
        self._ready = ready
        self._slots = threading.BoundedSemaphore(workers)
        self._lock = threading.RLock()
        self._running: dict[int | str, threading.Event] = {}
        self._idle = threading.Condition(self._lock)

    # -- output -------------------------------------------------------------

    def _send(self, message: dict[str, Any], owner: threading.Event | None = None) -> None:
        with self._lock:
            # A request that was cancelled or finished may not speak again.
            if owner is not None and self._running.get(message["id"]) is not owner:
                return
            try:
                line = encode(message)
            except (TypeError, ValueError) as exc:
                log.error("Unsendable answer for %s: %s", message.get("id"), exc)
                error = {"kind": "internal", "message": "the answer could not be encoded"}
                line = encode({"id": message.get("id"), "ok": False, "error": error})
            self._write(line)

    def _fail(
        self, request: int | str | None, error: ServiceError, owner: threading.Event | None = None
    ) -> None:
        self._send({"id": request, "ok": False, "error": error.to_dict()}, owner)

    # -- input --------------------------------------------------------------

    def handle(self, line: bytes) -> None:
        """Act on one line of input."""
        line = line.strip().removeprefix(b"\xef\xbb\xbf")
        if not line:
            return
        if len(line) > _MAX_LINE:
            self._fail(None, bad_request("the request is too long"))
            return
        try:
            request = json.loads(line.decode("utf-8"))
        except (UnicodeDecodeError, ValueError, RecursionError):
            self._fail(None, bad_request("the line is not JSON"))
            return
        if not isinstance(request, dict):
            self._fail(None, bad_request("a request is a JSON object"))
            return
        identifier = request.get("id")
        if isinstance(identifier, bool) or not isinstance(identifier, (int, str)):
            self._fail(None, bad_request("a request needs a number or text id"))
            return
        if request.get("cancel"):
            self.cancel(identifier)
            return
        name = request.get("method")
        if not isinstance(name, str):
            self._fail(identifier, bad_request("a request needs a method"))
            return
        event = threading.Event()
        with self._lock:
            if identifier in self._running:
                self._fail(None, bad_request(f"id {identifier!r} is already in use"))
                return
            self._running[identifier] = event
        threading.Thread(
            target=self._run,
            args=(identifier, name, request.get("params"), event),
            name=f"request-{identifier}",
            daemon=True,
        ).start()

    def cancel(self, identifier: int | str) -> None:
        with self._lock:
            event = self._running.get(identifier)
            if event is None:
                return
            event.set()
            self._send({"id": identifier, "ok": False, "error": CANCELLED})
            self._finish(identifier, event)

    def _finish(self, identifier: int | str, event: threading.Event) -> None:
        with self._lock:
            if self._running.get(identifier) is event:
                del self._running[identifier]
                self._idle.notify_all()

    def _run(self, identifier: int | str, name: str, params: Any, event: threading.Event) -> None:
        def progress(done: int, total: int | None, note: str) -> None:
            message = {"id": identifier, "event": "progress", "done": done, "total": total}
            self._send({**message, "note": note}, event)

        try:
            ctx = Context(self._cache, progress, event)
            while self._ready and name != "hello" and not self._ready.wait(0.1):
                ctx.check()
            with self._slots:
                ctx.check()
                result = registry.call(name, params, ctx)
                self._send({"id": identifier, "ok": True, "result": result}, event)
        except Cancelled:
            pass
        except BaseException as exc:
            error = classify(exc)
            if error.kind == "internal":
                log.exception("%s failed", name)
            self._fail(identifier, error, event)
        finally:
            self._finish(identifier, event)

    # -- lifetime -----------------------------------------------------------

    def serve(self, lines: Iterable[bytes], grace: float = 5.0) -> None:
        """Answer until input ends, then give running requests ``grace`` seconds."""
        for line in lines:
            self.handle(line)
        # Requests still waiting for the imports have not had their turn yet.
        if self._ready and self._running:
            self._ready.wait(_WARM_UP_LIMIT)
        self.drain(grace)

    def drain(self, grace: float) -> None:
        deadline = time.monotonic() + grace
        with self._lock:
            while self._running and (left := deadline - time.monotonic()) > 0:
                self._idle.wait(left)
            for event in self._running.values():
                event.set()
            self._running.clear()
