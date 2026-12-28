"""Review WinPrompt's open Standard rates. Never write the catalog or infer effective dates."""

import argparse
import http.client
import json
import re
import sys
from datetime import datetime
from decimal import Decimal
from pathlib import Path
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
CATALOG = ROOT / "resources/pricing/standard.json"
PRICING = "https://developers.openai.com/api/docs/pricing.md"
# Pricing reviews compare one reproducible model list. WinPrompt checks
# the range of compatible installed CLI versions separately.
CODEX_CATALOG_VERSION = "0.180.0"
LIMIT = 2 * 1024 * 1024
COLUMNS = ["Input", "Output", "Cached input", "30m write", "12h write"]


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def model_source():
    number = r"(?:0|[1-9][0-9]*)"
    require(re.fullmatch(rf"{number}\.{number}\.{number}", CODEX_CATALOG_VERSION),
            "Expected one stable Codex model catalog version")
    return (f"https://raw.githubusercontent.com/openai/codex/rust-v{CODEX_CATALOG_VERSION}/"
            "codex-rs/models-manager/models.json")


def read_source(url, offline):
    address = urlsplit(url)
    if offline is not None:
        with (offline / Path(address.path).name).open("rb") as file:
            body = file.read(LIMIT + 1)
    else:
        connection = http.client.HTTPSConnection(address.hostname, timeout=15)
        try:
            connection.request("GET", address.path)
            with connection.getresponse() as response:
                require(response.status == 200, f"HTTP {response.status} for {url}")
                require(response.length is None or response.length <= LIMIT, f"Oversized {url}")
                body = response.read(LIMIT + 1)
                require(response.length in (None, 0), f"Incomplete download of {url}")
        finally:
            connection.close()

    require(0 < len(body) <= LIMIT, f"Unexpected size of {url}")
    return body.decode("utf-8")


def read_json(text):
    def unique(pairs):
        obj = dict(pairs)
        require(len(obj) == len(pairs), "Duplicate JSON key")
        return obj

    return json.loads(text, object_pairs_hook=unique)


def rows(block, columns):
    lines = block.splitlines()
    header = "| " + " | ".join(columns) + " |"
    require(len(lines) > 2 and lines[:2] == [header, "| --- " * len(columns) + "|"],
            f"Missing or changed table for {header}")
    for line in lines[2:]:
        cells = [part.strip() for part in line.split("|")]
        require(len(cells) == len(columns) + 2 and cells[0] == cells[-1] == "",
                "Malformed Standard row")
        yield cells[1:-1]


def microdollars(cell):
    if cell == "-":
        return None
    require(re.fullmatch(r"\$[0-9]{1,9}(?:\.[0-9]{1,6})?", cell), "Unexpected USD value")
    amount = int(Decimal(cell[1:]) * 1_000_000)
    require(amount > 0, "Zero rate needs review")
    return amount


def rates(cells):
    ordinary, output, read, write, _write_12h = map(microdollars, cells)
    require(ordinary and output, "Standard input or output missing")
    return dict(input=ordinary, read=read, write=write, output=output)


def model_id(value):
    require(re.fullmatch(r"[a-z0-9][a-z0-9.-]{0,127}", value), "Unexpected model identifier")
    return value


def standard(markdown):
    blocks = [p.strip() for p in re.split(r"\n\s*\n", markdown.replace("\r\n", "\n")) if p.strip()]

    def after(section, length):
        anchor = f'<a id="{section}"></a>'
        require(blocks.count(anchor) == 1, f"Missing or duplicate section {section}")
        start = blocks.index(anchor) + 1
        return blocks[start:start + length]

    tier = ["Speed", "Prices per 1M tokens.", "Standard"]
    require(blocks.count("### Standard pricing data") == 1, "Missing or duplicate Standard table")
    text = after("text-tokens", 9)
    require(len(text) == 9 and text[0] == "Flagship models" and
            text[2:6] == tier + ["### Standard pricing data"] and
            text[8] == '<a id="background-completion-windows"></a>', "Standard text section changed")
    rule = text[1]
    require(re.fullmatch(
            r"[^*\d]+\*\*Long\*\* rates, use \*\*Short\*\* [^*\d]+ up to (272,000) input tokens, "
            r"including cached input\. Above \1 input tokens, Long rates apply to all input and "
            r"output tokens [^*\d.]+\.", rule),
            "Long-context rule changed")

    special = after("specialized-models", 8)
    require(len(special) == 8 and
            special[:5] == ["Specialized models"] + tier + ["### Grouped Pricing Table data"] and
            "|" not in special[6] and "codex" not in special[6].lower() and special[7] == "Fast",
            "Specialized Standard section changed")
    result = {}

    def add(name, normal, long=None):
        require(model_id(name) not in result, f"Duplicate Standard model {name}")
        result[name] = dict(normal=rates(normal), long=rates(long) if long else None)

    contexts = [f"{size} context {field.lower()}" for size in ("Short", "Long") for field in COLUMNS]
    for label, *values in rows(text[6], ["Model"] + contexts):
        add(label.removesuffix(" (<272K context length)"), values[:5], values[5:])
    for name, *values in rows(text[7], ["Model"] + COLUMNS[:3]):
        add(name, values + ["-", "-"])

    codex = [row for row in rows(special[5], ["Category", "Model"] + COLUMNS) if row[0] == "Codex"]
    require(codex, "No Codex Standard rows")
    for _, name, *values in codex:
        add(name, values)
    return result


def visible(profile):
    models = {}
    for entry in profile["models"]:
        name = model_id(entry["slug"])
        require(name not in models and entry["visibility"] in ("list", "hide"),
                "Ambiguous Codex model or visibility")
        models[name] = entry["visibility"]
    listed = {name for name, visibility in models.items() if visibility == "list"}
    require(listed, "No visible Codex models")
    return listed


def compare(catalog, published, listed):
    require(catalog["schema"] == 1 and catalog["unit"] == "microdollars per million text tokens"
            and catalog["write_minutes"] == 30 and catalog["long_above_input"] == 272_000
            and PRICING in catalog["sources"], "Catalog pricing assumptions changed")
    active = {}
    names = set()
    for entry in catalog["models"]:
        if entry["before"] is not None:
            continue
        require(isinstance(entry["names"], list) and entry["names"], "Missing model names")
        for name in entry["names"]:
            require(model_id(name) not in names, f"Duplicate open model {name}")
            names.add(name)
        active[entry["names"][0]] = {key: entry[key] for key in ("normal", "long")}

    require(active, "No open prices")
    changed = {name for name, rate in active.items() if published.get(name) != rate}
    missing = listed - names
    aliases = (names - active.keys()) & published.keys()
    return active, changed, missing, aliases


def boundary(value):
    require(re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z", value),
            "Use a verified UTC boundary in YYYY-MM-DDTHH:MM:SSZ form")
    return datetime.strptime(value, "%Y-%m-%dT%H:%M:%SZ")


def draft(catalog, published, name, effective):
    """Prepare a replacement for one open interval. Keep the existing file intact."""
    at = boundary(effective)
    current = None
    for row in catalog["models"]:
        if name not in row["names"]:
            continue
        if row["before"] is not None:
            require(boundary(row["before"]) <= at, "Would overlap a closed interval")
            continue
        require(current is None and name == row["names"][0], "Review aliases separately")
        require(boundary(row["from"]) < at, "Would overwrite the existing interval")
        require(any(row[key] != published[name][key] for key in ("normal", "long")),
                "The open rates already match")
        current = row

    names = current["names"] if current else [name]
    require(not set(names[1:]).intersection(published), "An alias has a separate Standard price")
    previous = [{**current, "before": effective}] if current else []
    return previous + [{"names": names, "from": effective, "before": None, **published[name]}]


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", type=Path, help="directory with pricing.md and models.json")
    parser.add_argument("--show", help="print a review fragment for a published model")
    parser.add_argument("--from-utc", help="draft intervals for --show at a verified effective time")
    args = parser.parse_args(argv)
    if args.from_utc is not None:
        require(args.show is not None, "--from-utc requires --show")
        boundary(args.from_utc)

    catalog = read_json(CATALOG.read_text(encoding="utf-8"))
    models = model_source()
    published = standard(read_source(PRICING, args.offline))
    listed = visible(read_json(read_source(models, args.offline)))
    active, changed, missing, aliases = compare(catalog, published, listed)

    print(f"{len(active)} open models, {len(listed)} visible in Codex.", file=sys.stderr)
    print("Other Standard rows:", ", ".join(sorted(published.keys() - active.keys())), file=sys.stderr)
    review = changed | missing | aliases
    if args.show is not None:
        require(args.show in published, "No Standard row for the requested model")
    for name in sorted(review):
        issue = "new Codex model" if name in missing else "rates differ"
        if name in aliases:
            issue = "alias now has its own row"
        if name not in published:
            issue += ", no Standard row"
        print(f"Review {name} ({issue}).", file=sys.stderr)
    proposals = (review | ({args.show} if args.show else set())) & published.keys()
    if args.from_utc is not None:
        print(json.dumps(draft(catalog, published, args.show, args.from_utc), indent=2))
    elif proposals:
        print(json.dumps({name: published[name] for name in sorted(proposals)}, indent=2))
    if not review:
        print("Open rates match. Verify dates and aliases separately.", file=sys.stderr)
    return int(bool(review))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, http.client.HTTPException, ValueError, KeyError, TypeError,
            IndexError, RecursionError) as error:
        print(f"Pricing check failed: {error}", file=sys.stderr)
        sys.exit(2)
