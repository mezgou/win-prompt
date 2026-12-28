# History upgrade and rollback

Use this protocol for format changes and the final candidate. On an ordinary issue, run the relevant case only. The 0.3.1 beta used [0.2.1](https://github.com/mezgou/win-prompt/commit/f8c6d715e75a3a28f960f9863360011412ceaa6d) and [0.3.0](https://github.com/mezgou/win-prompt/commit/92b74d17faedd8cbc4af9ada1eec9b04b31e92da) as historical controls with V1 preferences, schema 1 and decoder 2.

## Fixture

Use fresh private roots and generated JSONL and Zstandard sources. Include spaces, URI characters and Unicode. Use the same Windows account across a sequence so its protected key remains readable. Build exact old and new revisions separately. Verify Git blobs, versions and hashes. Use a fresh process for each stage, alternate old and new, then reverse the order. The worker fixture exercises history and consent. The delivery gate separately tests installed executables on a clean machine.

## Cases

1. Save unrelated placement and period preferences. Require explicit permission before indexing. Interrupt a plain import only after observing a committed incomplete cursor. On reopen preserve permissions and resume. Repeat with an overlapping archive.
2. Append a duplicate and one incomplete line. Require one pending gap, no change to totals and exactly one new observation when the line completes. Compare all counters and unrounded costs to [the accounting reference](../architecture/05-usage.md).
3. Reproduce a temporary archive read failure with a Windows file lock. Release it without changing source bytes or timestamps. Reconcile or restart. Require exact totals and retirement of the read error. Keep independent malformed records visible. Reopen on the older supported version.
4. Cancel removal. Verify the database and settings stayed intact. Confirm with a locked key. The grant must be retired and pending cleanup durable. On reopen finish cleanup without access to the source directory. Verify no private key or index remains. Preserve source files and unrelated preferences.
5. Check future settings, schema, decoder and ambiguous revisions separately. Require intact protected data on rejection. Validate SQLite integrity and foreign keys for compatible indexes. Preserve all sources. Record only synthetic counts, version transitions and pass or fail evidence.

A change to the meaning of records needs an explicit decoder and reindex decision. Do not compare the old decoder's stored totals to a new parser without accounting for the difference.
