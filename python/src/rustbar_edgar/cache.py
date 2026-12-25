"""Cleaned results on disk, so a filing is only ever cleaned once.

Keys carry a fingerprint of this package and of edgartools: changing either
leaves old results behind. The cache is a convenience, so no fault in it may
fail a request.
"""

from __future__ import annotations

import hashlib
import json
import logging
import sqlite3
import threading
import time
import zlib
from functools import lru_cache
from importlib import metadata
from pathlib import Path
from typing import Any

log = logging.getLogger("rustbar_edgar.cache")

#: Lifetimes in seconds. A filing never changes; lists of them do.
FOREVER = float("inf")
DAY = 24 * 3600.0
LIST = 300.0
LIVE = 30.0
NEVER = 0.0

_MAX_BYTES = 512 * 1024 * 1024


@lru_cache(maxsize=1)
def code_version() -> str:
    digest = hashlib.sha256()
    root = Path(__file__).parent
    for path in sorted(root.rglob("*.py")):
        digest.update(path.relative_to(root).as_posix().encode())
        digest.update(path.read_bytes())
    digest.update(metadata.version("edgartools").encode())
    return digest.hexdigest()[:16]


def make_key(parts: object, version: str | None = None) -> str:
    text = json.dumps(parts, sort_keys=True, ensure_ascii=True, default=str)
    return hashlib.sha256(f"{version or code_version()}\n{text}".encode()).hexdigest()


class ResultCache:
    """``path=None`` keeps nothing."""

    def __init__(self, path: Path | None, max_bytes: int = _MAX_BYTES) -> None:
        self._path = path
        self._max_bytes = max_bytes
        self._lock = threading.Lock()
        self._written = 0  # bytes since the last prune
        self._db: sqlite3.Connection | None = None
        if path is not None:
            self._open()

    def _connect(self) -> sqlite3.Connection:
        assert self._path is not None
        self._path.parent.mkdir(parents=True, exist_ok=True)
        db = sqlite3.connect(self._path, timeout=5, check_same_thread=False)
        try:
            db.execute("PRAGMA journal_mode=WAL")
            db.execute("PRAGMA synchronous=NORMAL")
            db.execute(
                "CREATE TABLE IF NOT EXISTS results("
                "key TEXT PRIMARY KEY, value BLOB NOT NULL, size INTEGER NOT NULL,"
                " stored REAL NOT NULL, expires REAL)"
            )
            db.commit()
        except sqlite3.Error:
            db.close()
            raise
        return db

    def _open(self) -> None:
        try:
            try:
                self._db = self._connect()
            except sqlite3.DatabaseError as exc:
                if isinstance(exc, sqlite3.OperationalError):
                    raise
                log.warning("Rebuilding a damaged result cache: %s", exc)
                assert self._path is not None
                self._path.unlink(missing_ok=True)
                self._db = self._connect()
            self._prune()
        except (OSError, sqlite3.Error) as exc:
            log.warning("No result cache: %s", exc)
            self._db = None

    def _prune(self) -> None:
        assert self._db is not None
        with self._db:
            self._db.execute("DELETE FROM results WHERE expires < ?", (time.time(),))
            total = self._db.execute("SELECT COALESCE(SUM(size), 0) FROM results").fetchone()[0]
            if total > self._max_bytes:
                # Drop the oldest until three quarters of the room is left in use.
                excess = total - self._max_bytes * 3 // 4
                for key, size in self._db.execute(
                    "SELECT key, size FROM results ORDER BY stored"
                ).fetchall():
                    self._db.execute("DELETE FROM results WHERE key = ?", (key,))
                    excess -= size
                    if excess <= 0:
                        break

    def get(self, key: str) -> tuple[bool, Any]:
        """``(found, value)``."""
        if self._db is None:
            return False, None
        try:
            with self._lock:
                row = self._db.execute(
                    "SELECT value, expires FROM results WHERE key = ?", (key,)
                ).fetchone()
            if row is None or (row[1] is not None and row[1] < time.time()):
                return False, None
            return True, json.loads(zlib.decompress(row[0]))
        except (sqlite3.Error, zlib.error, ValueError) as exc:
            log.warning("Result cache read failed: %s", exc)
            return False, None

    def put(self, key: str, value: Any, ttl: float) -> None:
        if self._db is None or ttl <= 0:
            return
        try:
            blob = zlib.compress(
                json.dumps(value, ensure_ascii=False, allow_nan=False).encode(), 1
            )
            now = time.time()
            expires = None if ttl == FOREVER else now + ttl
            with self._lock:
                with self._db:
                    self._db.execute(
                        "INSERT OR REPLACE INTO results VALUES (?, ?, ?, ?, ?)",
                        (key, blob, len(blob), now, expires),
                    )
                # A long session must not outgrow the room until it restarts.
                self._written += len(blob)
                if self._written > self._max_bytes // 8:
                    self._written = 0
                    self._prune()
        except (sqlite3.Error, TypeError, ValueError) as exc:
            log.warning("Result cache write failed: %s", exc)

    def close(self) -> None:
        with self._lock:
            if self._db is not None:
                self._db.close()
                self._db = None


def default_cache() -> ResultCache:
    from rustbar_edgar import env

    return ResultCache(env.data_dir() / "results.sqlite")
