"""The cleaning rules of docs/edgar-contract.md, shared by every method.

``values``     cells to real types, footnote marks, percents, dates, nulls
``names``      people, firms, CIKs, accession numbers, CUSIPs, tickers
``facts``      one value per fact, restatements
``amendments`` what an amendment replaces
``calendar``   fiscal years and quarters from a period's own dates
``periods``    three-month quarters and trailing twelve months
``splits``     share figures on today's basis
``scale``      thousands/millions slips and 13F units
``checks``     accounting identities

Order for financial facts: ``splits.find_splits`` then ``splits.adjust_facts``
(before de-duplication, or every split comparative looks restated), then
``facts.dedupe``, then ``calendar``/``periods``, then ``scale`` and ``checks``.
"""
