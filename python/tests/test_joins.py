"""What edgartools asks of pyarrow, whichever version is there, and of its text blocks."""

import pyarrow as pa

from rustbar_edgar import guard


def test_pages_of_filings_are_joined_as_edgartools_asks():
    guard._joins_tables()
    guard._joins_tables()
    pages = [pa.table({"form": ["10-K"]}), pa.table({"form": ["10-Q"]})]
    assert pa.concat_tables(pages, mode="default").num_rows == 2
    assert pa.concat_tables(pages).num_rows == 2


def test_blocks_are_compared_without_being_drawn(monkeypatch):
    from edgar.xbrl import rendering, statements

    guard._plain_blocks()
    guard._plain_blocks()
    monkeypatch.setattr(rendering, "html_to_text", lambda html: 1 / 0)
    of = statements.TextBlock.of
    long = of("a", "<div><p>Debt</p><table><tr><td>Due</td><td>5</td></tr></table></div>", True)
    short = of("b", "<p>Due <b>5</b></p>", True)
    assert long.text.startswith("<div>") and long.normalized == "Debt Due 5"
    assert statements.drop_repeated_blocks([short, long]) == [long]
