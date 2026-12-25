"""The error kinds of the protocol and how any exception becomes one."""

from __future__ import annotations

from collections.abc import Iterator

KINDS = (
    "not_found",
    "no_data",
    "rate_limited",
    "network",
    "bad_request",
    "parse",
    "identity",
    "internal",
)

_MAX_MESSAGE = 500


class ServiceError(Exception):
    """An error a method raises on purpose, with its protocol kind."""

    def __init__(self, kind: str, message: str, retry_after: int | None = None) -> None:
        if kind not in KINDS:
            raise ValueError(f"unknown error kind {kind!r}")
        super().__init__(message)
        self.kind = kind
        self.message = message
        self.retry_after = retry_after

    def to_dict(self) -> dict[str, object]:
        out: dict[str, object] = {"kind": self.kind, "message": self.message}
        if self.retry_after is not None:
            out["retry_after"] = self.retry_after
        return out


class Cancelled(BaseException):
    """The caller cancelled. A BaseException so ``except Exception`` passes it on."""


def not_found(message: str) -> ServiceError:
    return ServiceError("not_found", message)


def no_data(message: str) -> ServiceError:
    return ServiceError("no_data", message)


def bad_request(message: str) -> ServiceError:
    return ServiceError("bad_request", message)


def parse_error(message: str) -> ServiceError:
    return ServiceError("parse", message)


def _chain(exc: BaseException) -> Iterator[BaseException]:
    seen: set[int] = set()
    current: BaseException | None = exc
    while current is not None and id(current) not in seen:
        seen.add(id(current))
        yield current
        current = current.__cause__ or current.__context__


def _short(exc: BaseException) -> str:
    """One readable paragraph: edgartools' messages can be whole banners."""
    text = str(getattr(exc, "message", "") or exc).strip()
    lines = [line.strip() for line in text.splitlines()]
    lines = [line for line in lines if line and set(line) != {"="}]
    text = " ".join(lines) or type(exc).__name__
    return text[:_MAX_MESSAGE]


def _status(exc: BaseException) -> int | None:
    status = getattr(exc, "status_code", None)
    if status is None:
        status = getattr(getattr(exc, "response", None), "status_code", None)
    return status if isinstance(status, int) else None


def _from_status(status: int, message: str) -> ServiceError:
    if status == 404:
        return ServiceError("not_found", message)
    if status == 429:
        return ServiceError("rate_limited", message, retry_after=600)
    if status == 403:
        return ServiceError(
            "identity",
            f"SEC refused the request: check the identity setting and the request rate. {message}",
        )
    return ServiceError("network", message)


def classify(exc: BaseException) -> ServiceError:
    """Turn any exception into the protocol's error."""
    if isinstance(exc, ServiceError):
        return exc

    import httpx2
    from edgar import exceptions as ee

    for error in _chain(exc):
        if isinstance(error, ServiceError):
            return error
        if isinstance(error, ee.TooManyRequestsError):
            wait = getattr(error, "retry_after", None) or 600
            return ServiceError("rate_limited", "SEC's request limit was exceeded.", int(wait))
        if isinstance(error, ee.IdentityError):
            return ServiceError("identity", _short(error))
        if isinstance(error, (ee.TransportError, httpx2.HTTPStatusError)):
            status = _status(error)
            if status is not None and status != 200:
                return _from_status(status, _short(error))
            return ServiceError("network", _short(error))
        if isinstance(error, (httpx2.TransportError, ConnectionError, TimeoutError)):
            return ServiceError("network", _short(error))

    # The outer exception names what failed; causes only matter for transport.
    no_data_types = (
        ee.StatementNotFoundError,
        ee.SegmentDataNotFoundError,
        ee.CompanyFactsNotFoundError,
    )
    if isinstance(exc, no_data_types):
        return ServiceError("no_data", _short(exc))
    if isinstance(exc, ee.NotFoundError):
        return ServiceError("not_found", _short(exc))
    if isinstance(exc, ee.ValidationError):
        return ServiceError("bad_request", _short(exc))
    if isinstance(exc, ee.ParsingError):
        return ServiceError("parse", _short(exc))
    return ServiceError("internal", f"{type(exc).__name__}: {_short(exc)}")
