"""Being a good client of SEC (docs/edgar-contract.md).

Every request that really leaves the machine passes through here, below
edgartools' HTTP cache, so cached answers are still served:

* one request pace for all processes, kept in a locked file;
* a 403 or 429 starts a cool-down for that host, shared by all processes, ten
  minutes and doubling; nothing is asked while it lasts;
* www.sec.gov and efts.sec.gov refuse the default identity, so they are not
  asked until the user has given their own.

SEC's refusal pages also become errors here. Parts of edgartools read them as
data and come back empty, which would show (and be cached) as "there is
nothing".
"""

from __future__ import annotations

import asyncio
import hashlib
import json
import logging
import os
import sys
import threading
import time
from collections.abc import Callable, Iterator
from contextlib import contextmanager
from pathlib import Path
from typing import Any

from rustbar_edgar import env
from rustbar_edgar.errors import ServiceError

log = logging.getLogger("rustbar_edgar.guard")

#: Hosts that want a name and contact e-mail.
DOCUMENT_HOSTS = frozenset({"www.sec.gov", "efts.sec.gov"})
_COOL_DOWN = 600.0
_LONGEST = 6 * 3600.0
_RATE_PAGE = b"Request Rate Threshold Exceeded"
_UNDECLARED_PAGE = b"Undeclared Automated Tool"

_MESSAGES = {
    "identity": (
        "SEC wants a contact name and e-mail before it serves documents. "
        "Set them in Settings, under Data source."
    ),
    "rate_limited": "SEC's request limit was exceeded. Wait before retrying.",
    "network": "SEC refused the request.",
}

_lock = threading.RLock()
_installed = False
_refusals = 0
_last: ServiceError | None = None


# --- shared state -----------------------------------------------------------


@contextmanager
def _locked(name: str) -> Iterator[Path]:
    """The folder's ``name`` file, held by this process alone."""
    folder = env.data_dir()
    with _lock:
        try:
            folder.mkdir(parents=True, exist_ok=True)
            handle = open(folder / f"{name}.lock", "a+b")
        except OSError as exc:
            log.warning("No shared state in %s: %s", folder, exc)
            yield folder / name
            return
        with handle:
            _os_lock(handle, True)
            try:
                yield folder / name
            finally:
                _os_lock(handle, False)


def _os_lock(handle: Any, take: bool) -> None:
    if sys.platform == "win32":
        import msvcrt

        handle.seek(0)
        if not take:
            msvcrt.locking(handle.fileno(), msvcrt.LK_UNLCK, 1)
            return
        while True:
            try:
                msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
                return
            except OSError:
                time.sleep(0.05)
    else:
        import fcntl

        fcntl.flock(handle.fileno(), fcntl.LOCK_EX if take else fcntl.LOCK_UN)


def _read(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError):
        return ""


def _write(path: Path, text: str) -> None:
    try:
        path.write_text(text, encoding="utf-8")
    except OSError as exc:
        log.warning("Cannot write %s: %s", path, exc)


def rate_limit() -> float:
    """Requests a second: the setting, and never faster than the folder allows.

    A ``rate-limit`` file in the data folder slows every process that shares it
    (development machines use 1).
    """
    limits = [float(env.MAX_RATE_LIMIT)]
    for text in (os.environ.get("EDGAR_RATE_LIMIT_PER_SEC", ""), _read(env.data_dir() / "rate-limit")):
        try:
            value = float(text.strip())
        except ValueError:
            continue
        if value > 0:
            limits.append(value)
    return min(limits)


def _pace() -> None:
    """Wait for this request's turn among all processes."""
    interval = 1.0 / rate_limit()
    with _locked("sec-pace") as path:
        try:
            last = float(_read(path))
        except ValueError:
            last = 0.0
        # A clock that was set back must not stall every request.
        wait = min(last + interval - time.time(), interval)
        if wait > 0:
            time.sleep(wait)
        _write(path, repr(time.time()))


def _identity() -> str:
    return hashlib.sha256(os.environ.get("EDGAR_IDENTITY", "").encode()).hexdigest()[:12]


def _cooldowns(path: Path) -> dict[str, dict[str, Any]]:
    try:
        data = json.loads(_read(path) or "{}")
    except ValueError:
        return {}
    return data if isinstance(data, dict) else {}


def _cooling(host: str) -> ServiceError | None:
    """The error to give while ``host`` is cooling down."""
    with _locked("sec-cooldown.json") as path:
        entry = _cooldowns(path).get(host)
    if not entry:
        return None
    left = float(entry.get("until", 0)) - time.time()
    kind = entry.get("kind", "rate_limited")
    # A new identity is the cure for an identity refusal.
    if left <= 0 or (kind == "identity" and entry.get("identity") != _identity()):
        return None
    return ServiceError(kind, _MESSAGES.get(kind, _MESSAGES["network"]), int(left) + 1)


def _start_cooldown(host: str, kind: str) -> int:
    with _locked("sec-cooldown.json") as path:
        state = _cooldowns(path)
        strikes = int(state.get(host, {}).get("strikes", 0)) + 1
        length = min(_COOL_DOWN * 2 ** min(strikes - 1, 10), _LONGEST)
        state[host] = {
            "until": time.time() + length,
            "strikes": strikes,
            "kind": kind,
            "identity": _identity(),
        }
        _write(path, json.dumps(state))
    return int(length)


def _forgive(host: str) -> None:
    """An answered request ends the doubling."""
    if host not in _read(env.data_dir() / "sec-cooldown.json"):
        return
    with _locked("sec-cooldown.json") as path:
        state = _cooldowns(path)
        if state.pop(host, None) is not None:
            _write(path, json.dumps(state))


# --- requests ---------------------------------------------------------------


def documents_allowed() -> bool:
    """Whether www.sec.gov and efts.sec.gov may be asked."""
    identity = os.environ.get("EDGAR_IDENTITY", "").strip()
    return identity.casefold() not in ("", env.DEFAULT_IDENTITY.casefold())


def refusals() -> tuple[int, ServiceError | None]:
    """How many requests have been refused so far, and the latest refusal."""
    with _lock:
        return _refusals, _last


def reset() -> None:
    """Forget refusals and cool-downs (tests)."""
    global _refusals, _last
    with _locked("sec-cooldown.json") as path:
        path.unlink(missing_ok=True)
    with _lock:
        _refusals, _last = 0, None


def _record(error: ServiceError) -> ServiceError:
    global _refusals, _last
    with _lock:
        _refusals += 1
        _last = error
    return error


def refusal(status: int, body: bytes) -> str | None:
    """The error kind a response stands for, or None when it is a real answer."""
    if status not in (403, 429):
        return None
    if status == 429 or _RATE_PAGE in body:
        return "rate_limited"
    if _UNDECLARED_PAGE in body:
        return "identity"
    return "network"


def _is_sec(host: str) -> bool:
    return host == "sec.gov" or host.endswith(".sec.gov")


def _admit(host: str) -> None:
    """Raise when this host must not be asked now."""
    if host in DOCUMENT_HOSTS and not documents_allowed():
        raise _record(ServiceError("identity", _MESSAGES["identity"]))
    cooling = _cooling(host)
    if cooling:
        raise _record(cooling)


def _refused(host: str, status: int, body: bytes) -> ServiceError:
    kind = refusal(status, body) or "network"
    seconds = _start_cooldown(host, kind)
    log.warning("SEC answered %s from %s; not asking again for %s s", status, host, seconds)
    return _record(ServiceError(kind, _MESSAGES[kind], seconds))


def through(request: Any, send: Callable[[], Any]) -> Any:
    """Send one request to the network, politely."""
    host = request.url.host
    if not _is_sec(host):
        return send()
    _admit(host)
    _pace()
    response = send()
    if response.status_code in (403, 429):
        body = response.read()
        response.close()
        raise _refused(host, response.status_code, body)
    _forgive(host)
    return response


async def through_async(request: Any, send: Callable[[], Any]) -> Any:
    host = request.url.host
    if not _is_sec(host):
        return await send()
    await asyncio.to_thread(_admit, host)
    await asyncio.to_thread(_pace)
    response = await send()
    if response.status_code in (403, 429):
        body = await response.aread()
        await response.aclose()
        raise _refused(host, response.status_code, body)
    _forgive(host)
    return response


def install() -> None:
    """Wrap httpx2's network transports, under edgartools' cache."""
    global _installed
    with _lock:
        if _installed:
            return
        _installed = True

    import httpx2

    send = httpx2.HTTPTransport.handle_request
    send_async = httpx2.AsyncHTTPTransport.handle_async_request

    def handle_request(transport, request, *args, **kwargs):
        return through(request, lambda: send(transport, request, *args, **kwargs))

    async def handle_async_request(transport, request, *args, **kwargs):
        return await through_async(
            request, lambda: send_async(transport, request, *args, **kwargs)
        )

    httpx2.HTTPTransport.handle_request = handle_request
    httpx2.AsyncHTTPTransport.handle_async_request = handle_async_request
    _heal_cache()
    _one_at_a_time()
    _joins_tables()
    _plain_blocks()


#: One lock per address being fetched.
_flights: dict[str, threading.Lock] = {}
_TRIES = 3


def _joins_tables() -> None:
    """edgartools 6.7 joins pages of filings with a ``mode`` pyarrow 27 dropped."""
    import inspect

    import pyarrow

    join = pyarrow.concat_tables
    if "mode" in inspect.signature(join).parameters:
        return

    def concat_tables(tables: Any, *args: Any, mode: str | None = None, **options: Any) -> Any:
        if mode is not None:
            options.setdefault("promote_options", mode)
        return join(tables, *args, **options)

    pyarrow.concat_tables = concat_tables


def _plain_blocks() -> None:
    """The text edgartools compares a filing's blocks by, without drawing it.

    It lays every block out as for a terminal, a minute and more for HSBC's risk
    review, when all that is asked of it is whether two blocks say the same.
    """
    from edgar.xbrl import statements

    block = statements.TextBlock
    of = block.of

    def fast(concept: str, value: str, raw_html: bool = False) -> Any:
        if not raw_html:
            return of(concept, value, raw_html)
        import lxml.html

        try:
            plain = " ".join(lxml.html.fromstring(f"<div>{value}</div>").itertext())
        except (ValueError, lxml.etree.LxmlError):
            plain = value
        return block(concept, value, plain)

    if getattr(of, "__name__", "") != "fast":
        block.of = staticmethod(fast)


def _one_at_a_time() -> None:
    """Requests for one address take turns through the cache.

    Run together they fetch it twice, and on Windows fail on each other's
    half-written entry (``PermissionError``, or a record that is not JSON).
    """
    from httpxthrottlecache.filecache.transport import CachingTransport

    handle = CachingTransport.handle_request

    def handle_request(transport, request):
        url = str(request.url)
        if request.method != "GET" or request.url.path.endswith(".zip"):
            return handle(transport, request)
        with _lock:
            flight = _flights.setdefault(url, threading.Lock())
        with flight:
            for attempt in range(1, _TRIES + 1):
                try:
                    response = handle(transport, request)
                    response.read()  # the entry is written as the body is read
                    return response
                except (PermissionError, ValueError):  # another process is writing it
                    if attempt == _TRIES:
                        raise
                    time.sleep(0.2 * attempt)

    CachingTransport.handle_request = handle_request


def _heal_cache() -> None:
    """Read a damaged cache entry as absent, so that it is fetched again.

    The cache writes an entry's record in place: a process stopped half way,
    or one reading at that moment, leaves text that is not JSON, and the
    address would fail for good.
    """
    from httpxthrottlecache.filecache.transport import FileCache

    look_up = FileCache.get_if_fresh

    def get_if_fresh(cache, *args, **kwargs):
        try:
            return look_up(cache, *args, **kwargs)
        except ValueError:
            # No path either: given one, the cache reads the record again to
            # ask SEC whether the entry has changed.
            log.warning("Damaged cache entry, fetching again")
            return False, None

    FileCache.get_if_fresh = get_if_fresh
