"""Process settings, applied before anything imports ``edgar``.

edgartools reads its environment at import time (URLs, rate limit, cache
folder) and prompts on stdin when no identity is set, so this runs from
``rustbar_edgar/__init__.py``.
"""

from __future__ import annotations

import os
import sys
from pathlib import Path

DEFAULT_IDENTITY = "RustBar Desktop"
#: SEC allows ten requests a second; users get at most half of that.
MAX_RATE_LIMIT = 5


def default_data_dir() -> Path:
    """The per-user cache folder when RUSTBAR_EDGAR_DIR is not set."""
    if sys.platform == "win32":
        base = os.environ.get("LOCALAPPDATA") or str(Path.home() / "AppData" / "Local")
        return Path(base) / "RustBar" / "edgar"
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Caches" / "RustBar" / "edgar"
    base = os.environ.get("XDG_CACHE_HOME") or str(Path.home() / ".cache")
    return Path(base) / "rustbar" / "edgar"


def data_dir() -> Path:
    """The folder that holds edgartools' HTTP cache and the cleaned results."""
    chosen = os.environ.get("RUSTBAR_EDGAR_DIR") or os.environ.get("EDGAR_LOCAL_DATA_DIR")
    return Path(chosen).expanduser().resolve() if chosen else default_data_dir()


def _rate_limit(raw: str | None) -> int:
    try:
        rate = int((raw or "").strip())
    except ValueError:
        return MAX_RATE_LIMIT
    return min(rate, MAX_RATE_LIMIT) if rate >= 1 else MAX_RATE_LIMIT


def configure() -> None:
    """Fill in the environment edgartools reads. Safe to call more than once."""
    if not os.environ.get("EDGAR_IDENTITY", "").strip():
        os.environ["EDGAR_IDENTITY"] = DEFAULT_IDENTITY
    root = data_dir()
    os.environ["EDGAR_LOCAL_DATA_DIR"] = str(root)
    if not os.environ.get("EDGAR_CACHE_DIR"):
        os.environ["EDGAR_CACHE_DIR"] = str(root / "cache")
    os.environ["EDGAR_RATE_LIMIT_PER_SEC"] = str(
        _rate_limit(os.environ.get("EDGAR_RATE_LIMIT_PER_SEC"))
    )
