"""What a method is given while it runs: progress, cancellation and the cache."""

from __future__ import annotations

import threading
import time
from collections.abc import Callable
from typing import Any

from rustbar_edgar.cache import FOREVER, ResultCache, make_key
from rustbar_edgar.clean.values import jsonable
from rustbar_edgar.errors import Cancelled

#: ``(done, total, note)``.
ProgressSink = Callable[[int, int | None, str], None]

_PROGRESS_EVERY = 0.05


class Context:
    def __init__(
        self,
        cache: ResultCache | None = None,
        progress: ProgressSink | None = None,
        cancel: threading.Event | None = None,
        refresh: bool = False,
    ) -> None:
        self.cache = cache or ResultCache(None)
        self.cancel = cancel or threading.Event()
        #: The caller asked for fresh data: cached results are rebuilt.
        self.refresh = refresh
        #: Cleared by :meth:`no_store` when this answer is incomplete.
        self.storable = True
        self._progress = progress
        self._reported = 0.0

    def check(self) -> None:
        """Stop here if the caller cancelled. Call between slow steps."""
        if self.cancel.is_set():
            raise Cancelled

    def progress(self, done: int, total: int | None = None, note: str = "") -> None:
        """Report how far along the work is; also checks for cancellation."""
        self.check()
        if self._progress is None:
            return
        now = time.monotonic()
        if done != total and now - self._reported < _PROGRESS_EVERY:
            return
        self._reported = now
        self._progress(done, total, note)

    def no_store(self) -> None:
        """Keep this answer out of the cache: part of it could not be fetched."""
        self.storable = False

    def cached(self, parts: object, build: Callable[[], Any], ttl: float = FOREVER) -> Any:
        """A cleaned piece of an answer, kept across requests.

        ``parts`` must name everything the result depends on, normally the
        accession numbers it was read from.
        """
        self.check()
        key = make_key(["part", parts])
        if not self.refresh:
            found, value = self.cache.get(key)
            if found:
                return value
        value = jsonable(build())
        self.cache.put(key, value, ttl)
        return value
