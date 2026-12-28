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
GPT-6.3 Astra release to 11 December. GPT-5.6 Sol uses its regular price only
from 2 December, leaving the earlier promotional transition unpriced.
These are the supported ranges for this reference catalog. For a correction,
verify the sources, split intervals where needed, update the catalog date,
and rerun the model, threshold and history replay tests. No runtime download is involved.
