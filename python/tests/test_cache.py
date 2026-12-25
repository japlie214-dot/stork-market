import time

from rustbar_edgar import cache
from rustbar_edgar.context import Context


def test_values_survive_a_restart(tmp_path):
    path = tmp_path / "results.sqlite"
    first = cache.ResultCache(path)
    first.put("k", {"a": [1, None, "é"]}, cache.FOREVER)
    first.close()
    assert cache.ResultCache(path).get("k") == (True, {"a": [1, None, "é"]})


def test_lifetimes(tmp_path):
    store = cache.ResultCache(tmp_path / "r.sqlite")
    store.put("short", 1, 0.05)
    store.put("none", 2, cache.NEVER)
    assert store.get("short") == (True, 1)
    time.sleep(0.1)
    assert store.get("short") == (False, None)
    assert store.get("none") == (False, None)


def test_keys_change_with_the_code():
    assert cache.make_key(["m", {"a": 1}], "v1") != cache.make_key(["m", {"a": 1}], "v2")
    assert cache.make_key({"b": 2, "a": 1}) == cache.make_key({"a": 1, "b": 2})
    assert len(cache.code_version()) == 16


def test_a_damaged_file_is_rebuilt(tmp_path):
    path = tmp_path / "r.sqlite"
    path.write_bytes(b"this is not a database" * 100)
    store = cache.ResultCache(path)
    store.put("k", 1, cache.FOREVER)
    assert store.get("k") == (True, 1)


def test_an_unusable_cache_fails_no_request(tmp_path):
    (tmp_path / "file").write_text("x")
    store = cache.ResultCache(tmp_path / "file" / "r.sqlite")
    store.put("k", 1, cache.FOREVER)
    assert store.get("k") == (False, None)
    assert cache.ResultCache(None).get("k") == (False, None)


def test_unsendable_values_are_not_stored(tmp_path):
    store = cache.ResultCache(tmp_path / "r.sqlite")
    store.put("nan", float("nan"), cache.FOREVER)
    store.put("set", {1}, cache.FOREVER)
    assert store.get("nan") == (False, None)
    assert store.get("set") == (False, None)


def test_the_oldest_are_pruned_past_the_size_limit(tmp_path):
    path = tmp_path / "r.sqlite"
    store = cache.ResultCache(path)
    for number in range(20):
        store.put(str(number), "x" * 1000 + str(number), cache.FOREVER)
    store.close()
    small = cache.ResultCache(path, max_bytes=200)
    assert small.get("0") == (False, None)
    assert small.get("19")[0]


def test_a_long_session_does_not_outgrow_the_room(tmp_path):
    store = cache.ResultCache(tmp_path / "r.sqlite", max_bytes=2000)
    for number in range(400):
        store.put(str(number), "x" * 1000 + str(number), cache.FOREVER)
    held = store._db.execute("SELECT SUM(size) FROM results").fetchone()[0]
    assert held <= 2000 + 2000 // 8 + 100
    assert store.get("399")[0]
    store.close()


def test_parts_are_built_once(tmp_path):
    store = cache.ResultCache(tmp_path / "r.sqlite")
    calls = []

    def build():
        calls.append(1)
        return {"n": float("nan")}

    assert Context(store).cached(["filing", "a"], build) == {"n": None}
    assert Context(store).cached(["filing", "a"], build) == {"n": None}
    assert len(calls) == 1
    Context(store, refresh=True).cached(["filing", "a"], build)
    assert len(calls) == 2
