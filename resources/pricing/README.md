# Standard API text prices

WinPrompt estimates the reference cost of observed Codex responses using
[OpenAI's Standard table](https://developers.openai.com/api/docs/pricing.md)
and [prompt caching rules](https://developers.openai.com/api/docs/guides/prompt-caching).
It uses the 30-minute cache write price because rollouts omit the cache lifetime.
The estimate excludes tool fees, discounts, regional adjustments and service tiers.
It cannot establish a bill or subscription allowance.

In `standard.json`, rates are integer microdollars per million tokens.
`names` lists exact model identifiers and verified aliases.
`from` is inclusive and `before` is exclusive, in UTC.
A null end extends the reference price until a catalog revision supersedes it.
A null category leaves responses with nonzero use of that category unpriced.
A null long rate means the normal rates apply regardless of input length.
For a model with a long rate, count all input including cache reads and writes
toward the threshold. Apply the chosen bracket to the whole response.

The initial catalog covers the 35-day history window starting 22 November 2026.
It lists every visible model key in the pinned
[Codex model catalog](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/models-manager/models.json).
Hidden review and specialist keys have no matching Standard text row.
The [GPT-5.6 Sol reference](https://developers.openai.com/api/docs/models/gpt-5.6-sol)
assigns the unsuffixed `gpt-5.6` alias to Sol.
The [API changelog](https://developers.openai.com/api/docs/changelog) dates the
GPT-6.3 Astra release to 11 December. WinPrompt starts the regular GPT-5.6
Sol reference range on 2 December UTC. This conservative cutoff leaves the
uncertain promotional transition unpriced.

## Check for changes

Run the developer check before shipping a catalog or changing the Codex
reference profile. It reads two public files over HTTPS without credentials.
The [Standard tables](https://developers.openai.com/api/docs/pricing.md)
supply the rates. The model list comes from the reviewed tag pinned by
`CODEX_CATALOG_VERSION` in `tools/check_pricing.py`. Keep that pin and the
catalog link above in sync. The app checks compatible CLI versions separately
at runtime. WinPrompt and Cargo run without this tool.

Use Python 3.9 or later from the repository root. No extra packages are needed.

```powershell
python -B tools/check_pricing.py
python -B tools/check_pricing.py --show gpt-6-luna
python -B -m unittest discover -s tools -p test_check_pricing.py
```

Use `--offline DIR` to replay saved `pricing.md` and `models.json`. The tests
always run offline. Diagnostics go to standard error. Standard output contains
JSON proposals for changed or requested models. The command keeps the catalog
file intact.

| Exit code | Meaning |
| --- | --- |
| 0 | All open rates match and the pinned visible models have entries. |
| 1 | Review changed rates, missing models or aliases published separately. |
| 2 | The comparison or draft failed. Check source format and assumptions. |

The [models API](https://developers.openai.com/api/reference/resources/models/methods/list/)
lists model metadata. The public pricing table gives current rates without a
complete history of changes. Verify effective times, aliases and promotions
against the model pages and changelog. Leave uncertain periods unpriced.

For a verified change, pass `--show MODEL --from-utc YYYY-MM-DDTHH:MM:SSZ`
to draft the replacement intervals for that model. Inspect both the closing
and opening rows, including any inherited aliases. Keep earlier closed rows,
update the catalog revision and sources, and run the check again. Test
historical replay, thresholds, missing categories and the new boundary before
shipping. Users get the reviewed rates with the next build, with no background
network requests or pricing credentials.
