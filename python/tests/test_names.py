import pytest

from rustbar_edgar.clean import names


@pytest.mark.parametrize(
    "raw, expected",
    [
        (320193, "0000320193"),
        ("320193", "0000320193"),
        ("0000320193", "0000320193"),
        ("CIK0000320193", "0000320193"),
        ("cik: 320193", "0000320193"),
        (320193.0, "0000320193"),
        (0, None),
        (-1, None),
        (10**10, None),
        ("AAPL", None),
        ("12345678901", None),
        (True, None),
        (1.5, None),
        (None, None),
    ],
)
def test_cik(raw, expected):
    assert names.cik10(raw) == expected


def test_accession_numbers():
    assert names.accession("000032019326000123") == "0000320193-26-000123"
    assert names.accession(" 0000320193-26-000123 ") == "0000320193-26-000123"
    for bad in ("0000320193-26-00012", "x", "", None, "0000320193-26-000123; rm"):
        assert names.accession(bad) is None


@pytest.mark.parametrize(
    "raw, expected",
    [
        ("037833100", ("037833100", True)),  # Apple
        ("594918104", ("594918104", True)),  # Microsoft
        ("38259P508", ("38259P508", True)),
        ("G1151C101", ("G1151C101", True)),  # a CINS number
        ("38259p508", ("38259P508", True)),
        ("03783310 0", ("037833100", True)),
        ("37833100", ("037833100", True)),  # a lost leading zero
        ("037833101", ("037833101", False)),  # wrong check digit
        ("12345", ("12345", False)),
        ("000000000", (None, False)),
        ("999999999", (None, False)),
        ("", (None, False)),
        (None, (None, False)),
        ("!!!!!!!!!", ("!!!!!!!!!", False)),
    ],
)
def test_cusip(raw, expected):
    assert names.cusip(raw) == expected


def test_tickers():
    assert names.ticker("brk.b") == "BRK-B"
    assert names.ticker("BRK/B") == "BRK-B"
    assert names.ticker(" aapl ") == "AAPL"
    for bad in ("", "APPLE INC.", "A" * 11, None, "$AAPL"):
        assert names.ticker(bad) is None


@pytest.mark.parametrize(
    "raw, expected",
    [
        ("Cook Timothy D", "Timothy D. Cook"),
        ("COOK TIMOTHY D", "Timothy D. Cook"),
        ("Cook, Timothy D.", "Timothy D. Cook"),
        ("Timothy D. Cook", "Timothy D. Cook"),
        ("O'BRIEN DEIRDRE", "Deirdre O'Brien"),
        ("MCDONALD JOHN", "John McDonald"),
        ("Van Dyke William", "William Van Dyke"),
        ("de Souza Francis", "Francis de Souza"),
        ("SMITH JOHN A JR", "John A. Smith Jr."),
        ("Smith John III", "John Smith III"),
        ("Smith, John, Jr.", "John Smith Jr."),
        ("GORE ALBERT", "Albert Gore"),
        ("MUSK", "Musk"),
        ("Cook\u00a0 Timothy  D", "Timothy D. Cook"),
        ("", None),
        (None, None),
    ],
)
def test_people_have_one_spelling(raw, expected):
    assert names.person_name(raw) == expected


def test_names_written_first_name_first():
    assert names.person_name("Luca Maestri", order="first_last") == "Luca Maestri"
    assert names.person_name("JANE VAN DYKE", order="first_last") == "Jane Van Dyke"
    assert names.person_name("John Smith, Jr.", order="first_last") == "John Smith Jr."


def test_firms_are_not_reordered():
    assert names.person_name("BERKSHIRE HATHAWAY INC") == "Berkshire Hathaway Inc."
    assert names.person_name("VANGUARD GROUP INC") == "Vanguard Group Inc."


@pytest.mark.parametrize(
    "raw, expected",
    [
        ("APPLE INC", "Apple Inc."),
        ("Apple Inc.", "Apple Inc."),
        ("APPLE INC /CA/", "Apple Inc."),
        ("MICROSOFT CORP", "Microsoft Corp."),
        ("JPMORGAN CHASE & CO", "Jpmorgan Chase & Co."),
        ("BANK OF AMERICA CORP /DE/", "Bank of America Corp."),
        ("PNC FINANCIAL SERVICES GROUP, INC.", "PNC Financial Services Group, Inc."),
        ("MACY'S, INC.", "Macy's, Inc."),
        ("BLACKROCK ETF TRUST II", "Blackrock ETF Trust II"),
        ("NVIDIA CORP", "Nvidia Corp."),
        ("eBay Inc.", "eBay Inc."),
        (None, None),
    ],
)
def test_firm_names(raw, expected):
    assert names.firm_name(raw) == expected


def test_name_keys_match_spellings():
    same = ["APPLE INC", "Apple Inc.", "apple", "APPLE INC /CA/", "Apple Company"]
    assert len({names.name_key(n) for n in same}) == 1
    assert names.name_key("JPMORGAN CHASE & CO") == names.name_key("JPMorgan Chase and Company")
    assert names.name_key("The Company") != ""
    assert names.name_key(None) == ""
