-- Migration v2: multi-office dynamic radius with audit snapshots.
-- Data backfill and final NOT NULL / CHECK constraints are applied by
-- migrations::run() inside the same transaction (they depend on the seed office).

CREATE TABLE IF NOT EXISTS offices (
    id BIGSERIAL PRIMARY KEY,
    code TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    latitude DOUBLE PRECISION NOT NULL CHECK (latitude BETWEEN -90 AND 90),
    longitude DOUBLE PRECISION NOT NULL CHECK (longitude BETWEEN -180 AND 180),
    radius_m DOUBLE PRECISION NOT NULL CHECK (radius_m BETWEEN 10 AND 10000),
    address TEXT,
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS office_radius_history (
    id BIGSERIAL PRIMARY KEY,
    office_id BIGINT NOT NULL REFERENCES offices(id) ON DELETE CASCADE,
    old_radius_m DOUBLE PRECISION,
    new_radius_m DOUBLE PRECISION NOT NULL,
    changed_by BIGINT REFERENCES employees(id),
    changed_at TEXT NOT NULL,
    reason TEXT
);

ALTER TABLE employees ADD COLUMN office_id BIGINT REFERENCES offices(id) ON DELETE SET NULL;
ALTER TABLE employees ADD COLUMN radius_override_m DOUBLE PRECISION
    CHECK (radius_override_m IS NULL OR radius_override_m BETWEEN 10 AND 10000);

ALTER TABLE attendance RENAME COLUMN lat TO latitude;
ALTER TABLE attendance RENAME COLUMN lon TO longitude;

ALTER TABLE attendance ADD COLUMN local_date TEXT;
ALTER TABLE attendance ADD COLUMN timezone TEXT NOT NULL DEFAULT 'Asia/Jakarta';
ALTER TABLE attendance ADD COLUMN office_id BIGINT REFERENCES offices(id);
ALTER TABLE attendance ADD COLUMN office_name TEXT;
ALTER TABLE attendance ADD COLUMN office_lat DOUBLE PRECISION;
ALTER TABLE attendance ADD COLUMN office_lon DOUBLE PRECISION;
ALTER TABLE attendance ADD COLUMN office_radius_m DOUBLE PRECISION;
ALTER TABLE attendance ADD COLUMN address TEXT;
ALTER TABLE attendance ADD COLUMN photo_sha256 TEXT;
ALTER TABLE attendance ADD COLUMN range_status TEXT;
