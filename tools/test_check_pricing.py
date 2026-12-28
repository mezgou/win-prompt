"""Offline checks with fabricated models, rates and review dates."""

import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import check_pricing as check

PAGE = """<a id="text-tokens"></a>

Flagship models

For **Long** rates, use **Short** for prompts up to 272,000 input tokens, including cached input. Above 272,000 input tokens, Long rates apply to all input and output tokens per request.

Speed

Prices per 1M tokens.

Standard

### Standard pricing data

| Model | Short context input | Short context output | Short context cached input | Short context 30m write | Short context 12h write | Long context input | Long context output | Long context cached input | Long context 30m write | Long context 12h write |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| sample (<272K context length) | $3 | $4 | $0.01 | $3.75 | $7.50 | $7 | $11 | $0.03 | $8.75 | $17.50 |

| Model | Input | Output | Cached input |
| --- | --- | --- | --- |
| small | $0.000001 | $0.99 | - |

<a id="background-completion-windows"></a>

Fast

| sample | $999 | $999 | - |

<a id="specialized-models"></a>

Specialized models

Speed

Prices per 1M tokens.

Standard

### Grouped Pricing Table data

| Category | Model | Input | Output | Cached input | 30m write | 12h write |
| --- | --- | --- | --- | --- | --- | --- |
| Codex | specialty | $1.75 | $12 | $0.123456 | - | - |
| Other | unrelated | Free | - | - | - | - |

Other promotions.

Fast

| Codex | specialty | $999 | $999 | - |
"""

PROFILE = {"models": [{"slug": "sample", "visibility": "list"},
                      {"slug": "hidden", "visibility": "hide"}]}


def catalog():
    current = {"names": ["sample", "alternate"], "from": "2025-01-01T00:00:00Z",
               "before": None, **check.standard(PAGE)["sample"]}
    old = {**current, "from": "2024-01-01T00:00:00Z", "before": current["from"],
           "normal": {**current["normal"], "input": 1}}
    return {"schema": 1, "unit": "microdollars per million text tokens", "write_minutes": 30,
            "long_above_input": 272000, "sources": [check.PRICING], "models": [old, current]}


class PricingTests(unittest.TestCase):
    def test_review_uses_the_documented_model_catalog_independent_of_cli_detection(self):
        guide = (check.CATALOG.parent / "README.md").read_text(encoding="utf-8")
        with patch.object(Path, "read_text", side_effect=AssertionError("Rust source lookup")):
            source = check.model_source()
        link = source.replace("raw.githubusercontent.com/openai/codex/",
                              "github.com/openai/codex/blob/")
        self.assertIn(f"[Codex model catalog]({link})", guide)

    def test_catalog_pin_selects_only_one_stable_public_model_list(self):
        with patch.object(check, "CODEX_CATALOG_VERSION", "5.12.3"):
            self.assertEqual(check.model_source(),
                             "https://raw.githubusercontent.com/openai/codex/rust-v5.12.3/"
                             "codex-rs/models-manager/models.json")
        for invalid in ("", "5.12.3\n5.12.3", "5.12.3/untrusted", "5.12", "05.12.3",
                        "5.12.3-rc.1", "5.12.3+build", "5.12.3\n", "5.12.\uff13"):
            with self.subTest(version=invalid), patch.object(check, "CODEX_CATALOG_VERSION", invalid):
                with self.assertRaises(ValueError):
                    check.model_source()

    def test_review_intervals_preserve_history_and_do_not_invent_aliases(self):
        published = check.standard(PAGE.replace("$4 |", "$5 |"))
        data = catalog()
        start = "2026-03-04T05:06:07Z"
        previous, revised = check.draft(data, published, "sample", start)
        self.assertEqual(previous, {**data["models"][1], "before": start})
        self.assertEqual(revised, {**data["models"][1], "from": start, **published["sample"]})
        self.assertEqual(check.draft(data, published, "small", start),
                         [{"names": ["small"], "from": start, "before": None, **published["small"]}])
        self.assertEqual(data, catalog())

    def test_ambiguous_intervals_unchanged_prices_and_unknown_dates_fail(self):
        published = check.standard(PAGE.replace("$4 |", "$5 |"))
        start = "2026-03-04T05:06:07Z"
        for value in ("", "2025-01-01T00:00:00Z", "2024-01-01T00:00:01Z",
                      "2026-02-29T00:00:00Z", "2026-03-04", "2026-03-04T05:06:07"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                check.draft(catalog(), published, "sample", value)
        with self.assertRaises(ValueError):
            check.draft(catalog(), check.standard(PAGE), "sample", start)
        published["alternate"] = published["small"]
        for name in ("alternate", "sample"):
            with self.assertRaises(ValueError):
                check.draft(catalog(), published, name, start)

    def test_exact_rates_brackets_and_minutes(self):
        tables = check.standard(PAGE.replace("\n", "\r\n"))
        self.assertEqual(set(tables), {"sample", "small", "specialty"})
        self.assertEqual(tables["sample"]["normal"],
                         dict(input=3_000_000, read=10_000, write=3_750_000, output=4_000_000))
        self.assertEqual(tables["sample"]["long"],
                         dict(input=7_000_000, read=30_000, write=8_750_000, output=11_000_000))
        self.assertEqual(tables["small"],
                         dict(normal=dict(input=1, read=None, write=None, output=990_000), long=None))
        self.assertEqual(tables["specialty"]["normal"],
                         dict(input=1_750_000, read=123_456, write=None, output=12_000_000))

    def test_source_changes_fail_closed(self):
        for old, new in (("30m write", "24h write"), ("Standard", "Fast"), ("1M", "1K"),
                         ("272,000", "300,000"), ("including", "excluding"), ("272K", "300K"),
                         ("$3 | $4", "$3"), ("$0.01", "-1"), ("$4", "$0"), ("$7.50", "unknown"),
                         ("$0.000001", "$0.0000001"), ("$11", "-"), ("$3", "$3e2"),
                         ("small", "sample"), ("specialty", "sample"), ("Codex", "Other"),
                         ("<a id=", "<h2 id="), ("Other promotions.", "Promo for Codex.")):
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                check.standard(PAGE.replace(old, new, 1))

    def test_new_and_missing_models_and_alias_collisions(self):
        published = check.standard(PAGE.replace("sample (<", "alternate (<"))
        _, changed, missing, aliases = check.compare(catalog(), published, {"small", "unlisted"})
        self.assertEqual(changed, {"sample"})
        self.assertEqual(missing, {"small", "unlisted"})
        self.assertEqual(aliases, {"alternate"})

    def test_ambiguous_and_empty_inputs(self):
        with self.assertRaises(ValueError):
            check.read_json('{"slug":"first","slug":"last"}')
        for models in ([], PROFILE["models"] * 2, [{"slug": "sample", "visibility": "new"}]):
            with self.assertRaises(ValueError):
                check.visible({"models": models})
        data = catalog()
        data["models"].append(data["models"][-1])
        with self.assertRaises(ValueError):
            check.compare(data, check.standard(PAGE), {"sample"})

    def test_download_rejects_redirects_truncation_and_oversized_input(self):
        for status, length, body in [(302, 0, b"x"), (200, 12, b"partial"),
                                     (200, check.LIMIT + 1, b"x"), (200, None, b"")]:
            with self.subTest(status=status, length=length), patch.object(
                    check.http.client, "HTTPSConnection") as https:
                connection = https.return_value
                response = connection.getresponse.return_value.__enter__.return_value
                response.status, response.length = status, length
                response.read.return_value = body
                with self.assertRaises(ValueError):
                    check.read_source(check.PRICING, None)
                connection.request.assert_called_once_with("GET", "/api/docs/pricing.md")
                connection.close.assert_called_once_with()

    def test_offline_review_keeps_history_and_only_proposes_rates(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(
                check.http.client, "HTTPSConnection", side_effect=AssertionError("network")):
            root = Path(folder)
            file = root / "standard.json"
            original = json.dumps(catalog())
            file.write_text(original, encoding="utf-8")
            (root / "models.json").write_text(json.dumps(PROFILE), encoding="utf-8")
            for page, status in ((PAGE, 0), (PAGE.replace("$3.75", "$4.25"), 1)):
                (root / "pricing.md").write_text(page, encoding="utf-8")
                out, err = io.StringIO(), io.StringIO()
                with patch.object(check, "CATALOG", file), contextlib.redirect_stdout(out), \
                        contextlib.redirect_stderr(err):
                    self.assertEqual(check.main(["--offline", folder]), status)
                self.assertEqual(file.read_text(encoding="utf-8"), original)
                if status:
                    proposal = json.loads(out.getvalue())["sample"]
                    self.assertEqual(set(proposal), {"normal", "long"})
                    self.assertEqual(proposal["normal"]["write"], 4_250_000)
                else:
                    self.assertEqual(out.getvalue(), "")

            out = io.StringIO()
            with patch.object(check, "CATALOG", file), contextlib.redirect_stdout(out), \
                    contextlib.redirect_stderr(io.StringIO()):
                start = "2026-03-04T05:06:07Z"
                status = check.main(["--offline", folder, "--show", "sample", "--from-utc", start])
            self.assertEqual(status, 1)
            self.assertEqual(file.read_text(encoding="utf-8"), original)
            previous, revised = json.loads(out.getvalue())
            self.assertEqual(previous["before"], start)
            self.assertEqual(revised["from"], start)
            self.assertEqual(revised["normal"]["write"], 4_250_000)


if __name__ == "__main__":
    unittest.main()
