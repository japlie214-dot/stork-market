"""The method registry.

A method is a function ``handler(ctx, **params)`` returning a ``Dataset``,
``datasets(...)`` or ``document(...)``, registered with :func:`method`. Every
module in ``rustbar_edgar.methods`` is imported at start, so adding a file
there is all it takes::

    @method(
        "insiders", title="Insider trades",
        params=[Param("company", "company", required=True), Param("limit", "int", default=100)],
        forms=["3", "4", "5"], cache=cache.LIST,
    )
    def insiders(ctx: Context, company: str, limit: int) -> Dataset: ...

Parameters arrive converted to their type, with defaults filled in. ``refresh``
is accepted by every method and skips the cache. Raise ``errors.ServiceError``
for expected failures; anything else is classified by ``errors.classify``.
"""

from __future__ import annotations

import importlib
import logging
import pkgutil
import platform
from collections.abc import Callable, Iterable, Mapping
from dataclasses import dataclass
from importlib import metadata
from typing import Any

from rustbar_edgar import cache as caching
from rustbar_edgar import guard
from rustbar_edgar.clean import names, values
from rustbar_edgar.context import Context
from rustbar_edgar.dataset import Dataset
from rustbar_edgar.errors import ServiceError, bad_request

PROTOCOL = 1
log = logging.getLogger("rustbar_edgar")

PARAM_TYPES = frozenset("str int float bool date list company accession".split())
_MAX_TEXT = 500
_MAX_ITEMS = 200


@dataclass(frozen=True)
class Param:
    name: str
    type: str = "str"
    required: bool = False
    default: Any = None
    choices: tuple[str, ...] = ()
    description: str = ""
    minimum: int | float | None = None
    maximum: int | float | None = None

    def __post_init__(self) -> None:
        if self.type not in PARAM_TYPES:
            raise ValueError(f"parameter {self.name}: unknown type {self.type!r}")
        if self.name == "refresh":
            raise ValueError("'refresh' is reserved")

    def to_dict(self) -> dict[str, object]:
        return {
            "name": self.name,
            "type": self.type,
            "required": self.required,
            "default": self.default,
            "choices": list(self.choices),
            "description": self.description,
        }

    def convert(self, value: Any) -> Any:
        """The value in this parameter's type, or a ``bad_request``."""
        if self.type == "list":
            items = value.split(",") if isinstance(value, str) else value
            if not isinstance(items, list) or len(items) > _MAX_ITEMS:
                raise bad_request(f"{self.name}: a list or comma-separated text is needed")
            return [self._word(item) for item in items if str(item).strip()]
        match self.type:
            case "int" | "float":
                number = values.parse_number(value)
                if self.type == "int" and not isinstance(number, int):
                    number = None
                if number is None:
                    raise bad_request(f"{self.name}: {value!r:.60} is not a number")
                if self.minimum is not None and number < self.minimum:
                    raise bad_request(f"{self.name}: at least {self.minimum}")
                if self.maximum is not None:
                    number = min(number, self.maximum)
                return float(number) if self.type == "float" else number
            case "bool":
                flag = values.parse_bool(value)
                if flag is None:
                    raise bad_request(f"{self.name}: {value!r:.60} is not true or false")
                return flag
            case "date":
                day = values.parse_date(value)
                if day is None:
                    raise bad_request(f"{self.name}: {value!r:.60} is not a date (YYYY-MM-DD)")
                return day
            case "accession":
                number = names.accession(value)
                if number is None:
                    raise bad_request(f"{self.name}: {value!r:.60} is not an accession number")
                return number
            case _:
                return self._word(value)

    def _word(self, value: Any) -> str:
        if isinstance(value, bool) or not isinstance(value, (str, int)):
            raise bad_request(f"{self.name}: text is needed")
        text = values.normalise_text(str(value))
        if not text or len(text) > _MAX_TEXT:
            raise bad_request(f"{self.name}: empty or too long")
        if self.choices:
            for choice in self.choices:
                if choice.casefold() == text.casefold():
                    return choice
            raise bad_request(f"{self.name}: one of {', '.join(self.choices)}")
        return text


type Lifetime = float | Callable[[Mapping[str, Any]], float]


@dataclass(frozen=True)
class Method:
    name: str
    title: str
    params: tuple[Param, ...]
    forms: tuple[str, ...]
    lifetime: Lifetime
    handler: Callable[..., Any]

    def to_dict(self) -> dict[str, object]:
        return {
            "name": self.name,
            "title": self.title,
            "params": [p.to_dict() for p in self.params],
            "forms": list(self.forms),
        }

    def arguments(self, given: Mapping[str, Any]) -> dict[str, Any]:
        """Check and convert a request's ``params``."""
        known = {p.name for p in self.params}
        unknown = sorted(set(given) - known)
        if unknown:
            allowed = ", ".join(sorted(known)) or "none"
            raise bad_request(f"{self.name}: unknown parameter {unknown[0]!r} (allowed: {allowed})")
        out: dict[str, Any] = {}
        for param in self.params:
            value = given.get(param.name)
            if value is None or (isinstance(value, str) and not value.strip()):
                if param.required:
                    raise bad_request(f"{self.name}: {param.name} is required")
                out[param.name] = param.default
            else:
                out[param.name] = param.convert(value)
        return out


REGISTRY: dict[str, Method] = {}
#: Method modules that failed to import, with why.
LOAD_ERRORS: dict[str, str] = {}


def method(
    name: str,
    *,
    title: str,
    params: Iterable[Param] = (),
    forms: Iterable[str] = (),
    cache: Lifetime = caching.LIST,
) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
    """Register a handler. ``cache`` is the lifetime of its answers in seconds."""

    def register(handler: Callable[..., Any]) -> Callable[..., Any]:
        previous = REGISTRY.get(name)
        if previous and previous.handler.__qualname__ != handler.__qualname__:
            raise ValueError(f"method {name!r} is registered twice")
        REGISTRY[name] = Method(name, title, tuple(params), tuple(forms), cache, handler)
        return handler

    return register


def load_methods() -> dict[str, str]:
    """Import every method module. One that is broken must not take the rest."""
    from rustbar_edgar import methods

    for info in pkgutil.iter_modules(methods.__path__, methods.__name__ + "."):
        try:
            importlib.import_module(info.name)
        except Exception as exc:
            log.exception("Could not load %s", info.name)
            LOAD_ERRORS[info.name] = f"{type(exc).__name__}: {exc}"
    return LOAD_ERRORS


def describe() -> dict[str, object]:
    """The answer to ``hello``."""
    return {
        "protocol": PROTOCOL,
        "edgartools": metadata.version("edgartools"),
        "python": platform.python_version(),
        "methods": [m.to_dict() for name, m in sorted(REGISTRY.items()) if name != "hello"],
    }


@method("hello", title="Service description", cache=caching.NEVER)
def hello(ctx: Context) -> dict[str, object]:
    return describe()


def _tables(result: Any) -> list[dict[str, Any]]:
    if not isinstance(result, dict):
        return []
    if "rows" in result:
        return [result]
    return list(result.get("datasets", {}).values())


def _incomplete(result: Any, error: ServiceError) -> Any:
    """An answer built while SEC was refusing requests: warn, or fail if empty."""
    tables = _tables(result)
    if tables and not any(table["rows"] for table in tables):
        raise error
    for table in tables:
        table["warnings"].append(f"Possibly incomplete: {error.message}")
    return result


def call(name: str, params: Mapping[str, Any] | None, ctx: Context) -> Any:
    """Run a method and return its JSON-ready result."""
    found = REGISTRY.get(name)
    if found is None:
        raise bad_request(f"unknown method {name!r}")
    if params is None:
        params = {}
    if not isinstance(params, Mapping):
        raise bad_request("params must be an object")
    given = dict(params)
    refresh = values.parse_bool(given.pop("refresh", None))
    ctx.refresh = ctx.refresh or bool(refresh)
    arguments = found.arguments(given)

    ttl = found.lifetime(arguments) if callable(found.lifetime) else found.lifetime
    key = caching.make_key(["method", name, arguments]) if ttl > 0 else ""
    if key and not ctx.refresh:
        hit, value = ctx.cache.get(key)
        if hit:
            return value

    ctx.check()
    guard.install()
    refused_before, _ = guard.refusals()
    result = found.handler(ctx, **arguments)
    ctx.check()
    if isinstance(result, Dataset):
        result = result.to_dict()
    result = values.jsonable(result)
    refused, error = guard.refusals()
    if refused > refused_before and error:
        # A library swallowed a refusal: the answer may be missing things.
        ctx.no_store()
        result = _incomplete(result, error)
    if key and ctx.storable:
        ctx.cache.put(key, result, ttl)
    return result
