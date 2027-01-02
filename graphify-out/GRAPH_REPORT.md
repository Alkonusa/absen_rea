# Graph Report - absen  (2027-01-02)

## Corpus Check
- 22 files · ~15,563 words
- Verdict: corpus is large enough that graph structure adds value.
- Unclassified: 3 file(s) not represented in the graph (top: .example 1, (none) 1, .xapk 1)

## Summary
- 331 nodes · 861 edges · 14 communities (12 shown, 2 thin omitted)
- Extraction: 94% EXTRACTED · 6% INFERRED · 0% AMBIGUOUS · INFERRED: 49 edges (avg confidence: 0.81)
- Token cost: 0 input · 0 output

## Graph Freshness
- Built from commit: `f88d1333`
- Run `git rev-parse HEAD` and compare to check if the graph is stale.
- Run `graphify update .` after code changes (no API cost).

## Community Hubs (Navigation)
- db.rs
- src/api.rs
- anti_mock.rs
- tests/api.rs
- face.rs
- admin-web/src/main.rs
- core/src/lib.rs
- PolicyViolation
- attestation.rs
- absen-core
- absen-admin-web
- Settings
- db
- migrations.rs

## God Nodes (most connected - your core abstractions)
1. `clock()` - 27 edges
2. `AppState` - 26 edges
3. `enroll()` - 22 edges
4. `PolicyViolation` - 20 edges
5. `ApiResult` - 18 edges
6. `Settings` - 18 edges
7. `Db` - 17 edges
8. `require_auth()` - 15 edges
9. `admin_create_employee()` - 15 edges
10. `require_admin()` - 14 edges

## Surprising Connections (you probably didn't know these)
- `admin_create_employee()` --references--> `NewEmployee`  [INFERRED]
  crates/server/src/api.rs → crates/server/src/db.rs
- `inside_geofence()` --references--> `LocationFix`  [INFERRED]
  crates/core/src/geo.rs → crates/core/src/types.rs
- `evaluate_radius()` --references--> `LocationFix`  [INFERRED]
  crates/core/src/geo.rs → crates/core/src/types.rs
- `clock()` --calls--> `evaluate_radius()`  [INFERRED]
  crates/server/src/api.rs → crates/core/src/geo.rs
- `fix_at()` --references--> `LocationFix`  [INFERRED]
  crates/core/src/geo.rs → crates/core/src/types.rs

## Import Cycles
- 2-file cycle: `crates/core/src/geo.rs -> crates/core/src/lib.rs -> crates/core/src/geo.rs`
- 2-file cycle: `crates/core/src/anti_mock.rs -> crates/core/src/lib.rs -> crates/core/src/anti_mock.rs`
- 2-file cycle: `crates/core/src/face.rs -> crates/core/src/lib.rs -> crates/core/src/face.rs`

## Communities (14 total, 2 thin omitted)

### Community 0 - "db.rs"
Cohesion: 0.11
Nodes (23): Office, clock(), count_rows(), integrity_gate(), log_rejection(), consume_challenge(), create_session(), Db (+15 more)

### Community 1 - "src/api.rs"
Cohesion: 0.11
Nodes (35): admin_attendance(), admin_create_employee(), admin_employees(), admin_overview(), admin_rejections(), admin_settings(), admin_update_settings(), ApiError (+27 more)

### Community 2 - "anti_mock.rs"
Cohesion: 0.12
Nodes (30): any_mock_signal_rejects(), attestation_is_required(), clean_android_passes(), desktop_not_allowed_for_clock(), evaluate_device(), good_fix(), good_signals(), low_accuracy_rejected() (+22 more)

### Community 3 - "tests/api.rs"
Cohesion: 0.11
Nodes (16): challenge(), Ctx, DB_LOCK, fresh_database_uses_seed_office_when_no_legacy_policy(), full_flow_strict_anti_mock_and_monitoring(), good_location(), good_signals(), login() (+8 more)

### Community 4 - "face.rs"
Cohesion: 0.15
Nodes (21): cosine_similarity(), dimension_guard(), FaceError, BadDimension, BelowThreshold, DimensionMismatch, InvalidImage, LivenessTooLow (+13 more)

### Community 5 - "admin-web/src/main.rs"
Cohesion: 0.22
Nodes (13): App(), AttendanceTable(), AttRow, call(), CSS, EmployeesTab(), fmt_ts(), Login() (+5 more)

### Community 6 - "core/src/lib.rs"
Cohesion: 0.18
Nodes (22): distance_m(), EARTH_RADIUS_M, evaluate_radius(), fix_at(), Geofence, geofence_requires_accuracy(), GeofenceResult, GeoPoint (+14 more)

### Community 7 - "PolicyViolation"
Cohesion: 0.11
Nodes (17): PolicyViolation, AccuracyTooLow, AttestationFailed, AttestationInvalid, AttestationMissing, DeveloperOptionsEnabled, EmulatorDetected, HookDetected (+9 more)

### Community 8 - "attestation.rs"
Cohesion: 0.24
Nodes (5): AttestationPayload, HmacSha256, issue_dev_attestation(), sign_token(), verify_token()

### Community 11 - "Settings"
Cohesion: 0.13
Nodes (9): build_app(), photo_dir_ok(), Config, SeedOffice, Settings, SettingsPatch, app_with_config(), app_with_config_and_seed() (+1 more)

### Community 12 - "db"
Cohesion: 0.11
Nodes (18): container_name, environment, healthcheck, image, ports, restart, volumes, POSTGRES_DB (+10 more)

### Community 13 - "migrations.rs"
Cohesion: 0.24
Nodes (7): backfill_v2(), CURRENT_VERSION, legacy_office(), MIGRATION_V1_SQL, MIGRATIONS, run(), SeedOffice

## Knowledge Gaps
- **41 isolated node(s):** `Ok`, `OutsideRadius`, `AccuracyTooLow`, `InvalidCoordinates`, `In` (+36 more)
  These have ≤1 connection - possible missing edges. (Counts symbols only; 109 node(s) total have ≤1 connection when file, concept and rationale nodes are included.)
- **2 thin communities (<3 nodes) omitted from report** — run `graphify query` to explore isolated nodes.

## Suggested Questions
_Questions this graph is uniquely positioned to answer:_

- **Why does `PolicyViolation` connect `PolicyViolation` to `anti_mock.rs`, `core/src/lib.rs`?**
  _High betweenness centrality (0.094) - this node is a cross-community bridge._
- **Are the 6 inferred relationships involving `clock()` (e.g. with `cosine_similarity()` and `verify_face()`) actually correct?**
  _`clock()` has 6 INFERRED edges - model-reasoned connections that need verification._
- **What connects `Ok`, `OutsideRadius`, `AccuracyTooLow` to the rest of the system?**
  _41 weakly-connected nodes found - possible missing edges._
- **Should `db.rs` be split into smaller, more focused modules?**
  _Cohesion score 0.11411411411411411 - nodes in this community are weakly interconnected._
- **Why does `DeviceSignals` connect `anti_mock.rs` to `db.rs`, `src/api.rs`, `core/src/lib.rs`?**
  _High betweenness centrality (0.043) - this node is a cross-community bridge._
- **Are the 5 inferred relationships involving `enroll()` (e.g. with `normalize_embedding()` and `embedding_to_blob()`) actually correct?**
  _`enroll()` has 5 INFERRED edges - model-reasoned connections that need verification._
- **Should `src/api.rs` be split into smaller, more focused modules?**
  _Cohesion score 0.11367127496159754 - nodes in this community are weakly interconnected._