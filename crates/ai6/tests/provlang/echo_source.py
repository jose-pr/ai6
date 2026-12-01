"""A Source provider written in Python, served by guatiao's Python source.

The Station's kind descriptions are read from `ai6.kinds.json` beside this file, which the
test copies from `kinds.json`, so the descriptions are part of what the Station pins.
"""

import os

from guatiao import kinds, provide

__version__ = "1.0.0"
__all__ = ["Echo"]

_HERE = os.path.dirname(os.path.abspath(__file__))
with open(os.path.join(_HERE, "ai6.kinds.json"), encoding="utf-8") as document:
    _KINDS = kinds.kinds_of(document.read())

Source = _KINDS["ai6_source"]


class Echo(provide.Provider, Source):
    def poll(self, request):
        return {
            "items": [
                {
                    "id": "py/echo#1",
                    "title": "from python",
                    "body": "",
                    "url": None,
                    "labels": ["python"],
                    "author": None,
                    "updated": "2026-12-01T00:00:00Z",
                    "code": None,
                    "code_tag": None,
                    "event": None,
                }
            ],
            "cursor": "c1",
        }
