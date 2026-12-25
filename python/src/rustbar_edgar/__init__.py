"""RustBar's EDGAR data service: cleaned SEC data over stdio, built on edgartools."""

from rustbar_edgar import env

__version__ = "0.1.0"

env.configure()
