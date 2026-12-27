"""Regression tests for the pinned Premade runner Dockerfile fetch."""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
import urllib.error
from pathlib import Path
from unittest.mock import Mock

MODULE_PATH = (
    Path(__file__).resolve().parents[1] / "ci" / "prepare-premade-runner-context.py"
)
SPEC = importlib.util.spec_from_file_location("premade_runner_context", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
FETCH = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(FETCH)


class Response:
    status = 200
    headers = {"Server": "github", "X-GitHub-Request-Id": "test-id"}

    def __enter__(self):
        return self

    def __exit__(self, *_args):
        return None

    def geturl(self):
        return "https://raw.githubusercontent.com/example"

    def read(self):
        return b"FROM scratch\n"


class PinnedDockerfileFetchTests(unittest.TestCase):
    def test_retries_transient_503_then_succeeds(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            destination = Path(temporary) / "Dockerfile"
            unavailable = urllib.error.HTTPError(
                "https://raw.githubusercontent.com/example",
                503,
                "Unavailable",
                {"X-GitHub-Request-Id": "failure-id"},
                None,
            )
            opener = Mock(side_effect=[unavailable, Response()])
            sleeps = Mock()
            FETCH.fetch_pinned_file(
                "https://raw.githubusercontent.com/example",
                destination,
                opener=opener,
                sleep=sleeps,
            )
            self.assertEqual(destination.read_bytes(), b"FROM scratch\n")
            self.assertEqual(opener.call_count, 2)
            sleeps.assert_called_once_with(1)

    def test_does_not_retry_permanent_404(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            destination = Path(temporary) / "Dockerfile"
            missing = urllib.error.HTTPError(
                "https://raw.githubusercontent.com/example", 404, "Not Found", {}, None
            )
            opener = Mock(side_effect=missing)
            sleeps = Mock()
            with self.assertRaisesRegex(RuntimeError, "HTTP 404"):
                FETCH.fetch_pinned_file(
                    "https://raw.githubusercontent.com/example",
                    destination,
                    opener=opener,
                    sleep=sleeps,
                )
            opener.assert_called_once()
            sleeps.assert_not_called()
            self.assertFalse(destination.exists())


if __name__ == "__main__":
    unittest.main()
