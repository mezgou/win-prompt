CREATE TABLE meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    scope BLOB NOT NULL CHECK (length(scope) = 32),
    format INTEGER NOT NULL,
    decoder INTEGER NOT NULL,
    reconciled INTEGER
) STRICT;

CREATE TABLE source (
    key BLOB PRIMARY KEY CHECK (length(key) = 32),
    generation INTEGER NOT NULL CHECK (generation > 0),
    archive INTEGER NOT NULL CHECK (archive IN (0,1)),
    byte_length INTEGER NOT NULL CHECK (byte_length >= 0),
    modified INTEGER NOT NULL CHECK (modified >= 0),
    committed INTEGER NOT NULL CHECK (committed >= 0 AND (archive OR committed <= byte_length)),
    boundary BLOB NOT NULL CHECK (length(boundary) = 32),
    state TEXT NOT NULL CHECK (state IN ('reading','complete','pending','damaged')),
    seen INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE INDEX source_seen ON source(seen);
CREATE INDEX source_pending ON source(state) WHERE state = 'pending';
CREATE INDEX source_unfinished ON source(state) WHERE state = 'reading';

-- Legacy token-count diagnostics can precede modern usage in a resumed session.
-- Keep one UTC day per source generation, never a copy of the diagnostic payload.
CREATE TABLE source_day (
    source_key BLOB NOT NULL REFERENCES source(key) ON DELETE CASCADE,
    generation INTEGER NOT NULL CHECK (generation > 0),
    day_ms INTEGER NOT NULL CHECK (day_ms >= 0),
    PRIMARY KEY (source_key, generation, day_ms)
) STRICT, WITHOUT ROWID;

CREATE INDEX source_day_time ON source_day(day_ms);

-- A response remains unique regardless of its timestamp. Keep rows in
-- observation order so paging through retained dates only visits nearby pages.
CREATE TABLE fact (
    response BLOB NOT NULL UNIQUE CHECK (length(response) = 32),
    at_ms INTEGER NOT NULL CHECK (at_ms >= 0),
    attribution INTEGER NOT NULL CHECK (attribution IN (0,1)),
    model BLOB NOT NULL CHECK (length(model) = 32),
    input INTEGER NOT NULL CHECK (input >= 0),
    reads INTEGER NOT NULL CHECK (reads >= 0),
    writes INTEGER NOT NULL CHECK (writes >= 0 AND writes <= input - reads),
    output INTEGER NOT NULL CHECK (output >= 0),
    reasoning INTEGER NOT NULL CHECK (reasoning >= 0 AND reasoning <= output),
    total INTEGER NOT NULL CHECK (total = input + output),
    conflict INTEGER NOT NULL CHECK (conflict IN (0,1)),
    PRIMARY KEY (at_ms, response)
) STRICT, WITHOUT ROWID;

-- Preserve distinct later instants for period-specific attribution after clock or zone changes.
CREATE TABLE alternate_time (
    response BLOB NOT NULL REFERENCES fact(response) ON DELETE CASCADE,
    at_ms INTEGER NOT NULL CHECK (at_ms >= 0),
    PRIMARY KEY (response, at_ms)
) STRICT;

CREATE TABLE gap (
    source_key BLOB NOT NULL REFERENCES source(key) ON DELETE CASCADE,
    generation INTEGER NOT NULL,
    reason TEXT NOT NULL,
    at_ms INTEGER NOT NULL CHECK (at_ms >= -1),
    related BLOB NOT NULL CHECK (length(related) IN (0,32)),
    occurrences INTEGER NOT NULL CHECK (occurrences > 0),
    PRIMARY KEY (source_key, generation, reason, at_ms, related)
) STRICT;

CREATE INDEX gap_time ON gap(at_ms);
CREATE INDEX gap_related ON gap(related) WHERE length(related) > 0;

PRAGMA user_version = 1;
