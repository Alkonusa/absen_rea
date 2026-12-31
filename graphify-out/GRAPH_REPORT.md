# Graph Report - absen  (2026-12-31)

## Corpus Check
- cluster-only mode — file stats not available

## Summary
- 259 nodes · 696 edges · 11 communities (9 shown, 2 thin omitted)
- Extraction: 95% EXTRACTED · 5% INFERRED · 0% AMBIGUOUS · INFERRED: 35 edges (avg confidence: 0.83)
- Token cost: 0 input · 0 output

## Community Hubs (Navigation)
- Community 0
- Community 1
- Community 2
- Community 3
- Community 4
- Community 5
- Community 6
- Community 7
- Community 8
- Community 9
- Community 10

## God Nodes (most connected - your core abstractions)
1. `AppState` - 25 edges
2. `clock()` - 24 edges
3. `PolicyViolation` - 20 edges
4. `enroll()` - 20 edges
5. `ApiResult` - 18 edges
6. `Settings` - 17 edges
7. `require_auth()` - 15 edges
8. `FaceError` - 14 edges
9. `require_admin()` - 14 edges
10. `evaluate_device()` - 14 edges

## Surprising Connections (you probably didn't know these)
- `admin_create_employee()` --references--> `NewEmployee`  [INFERRED]
  crates/server/src/api.rs → crates/server/src/db.rs
- `main()` --calls--> `app_with_config()`  [INFERRED]
  crates/server/src/main.rs → crates/server/src/lib.rs
- `inside_geofence()` --references--> `LocationFix`  [INFERRED]
  crates/core/src/geo.rs → crates/core/src/types.rs
- `admin_create_employee()` --calls--> `hash_password()`  [INFERRED]
  crates/server/src/api.rs → crates/server/src/db.rs
- `admin_update_settings()` --calls--> `save_settings()`  [INFERRED]
  crates/server/src/api.rs → crates/server/src/db.rs

## Import Cycles
- 2-file cycle: `crates/core/src/anti_mock.rs -> crates/core/src/lib.rs -> crates/core/src/anti_mock.rs`
- 2-file cycle: `crates/core/src/face.rs -> crates/core/src/lib.rs -> crates/core/src/face.rs`
- 2-file cycle: `crates/core/src/geo.rs -> crates/core/src/lib.rs -> crates/core/src/geo.rs`

## Communities (11 total, 2 thin omitted)

### Community 0 - "Community 0"
Cohesion: 0.06
Nodes (26): build_app(), ChallengeReq, DevAttestReq, login(), LoginReq, LoginRes, photo_dir_ok(), random_hex() (+18 more)

### Community 1 - "Community 1"
Cohesion: 0.19
Nodes (27): admin_attendance(), admin_create_employee(), admin_employees(), admin_overview(), admin_rejections(), admin_settings(), admin_update_settings(), ApiError (+19 more)

### Community 2 - "Community 2"
Cohesion: 0.13
Nodes (30): any_mock_signal_rejects(), attestation_is_required(), clean_android_passes(), desktop_not_allowed_for_clock(), evaluate_device(), good_fix(), good_signals(), low_accuracy_rejected() (+22 more)

### Community 3 - "Community 3"
Cohesion: 0.13
Nodes (10): main(), challenge(), Ctx, full_flow_strict_anti_mock_and_monitoring(), good_location(), good_signals(), login(), SECRET (+2 more)

### Community 4 - "Community 4"
Cohesion: 0.16
Nodes (21): cosine_similarity(), dimension_guard(), FaceError, BadDimension, BelowThreshold, DimensionMismatch, InvalidImage, LivenessTooLow (+13 more)

### Community 5 - "Community 5"
Cohesion: 0.22
Nodes (13): App(), AttendanceTable(), AttRow, call(), CSS, EmployeesTab(), fmt_ts(), Login() (+5 more)

### Community 6 - "Community 6"
Cohesion: 0.18
Nodes (11): distance_m(), EARTH_RADIUS_M, Geofence, geofence_requires_accuracy(), GeofenceResult, GeoPoint, inside_geofence(), monas_to_bundaran_hi() (+3 more)

### Community 7 - "Community 7"
Cohesion: 0.11
Nodes (17): PolicyViolation, AccuracyTooLow, AttestationFailed, AttestationInvalid, AttestationMissing, DeveloperOptionsEnabled, EmulatorDetected, HookDetected (+9 more)

### Community 8 - "Community 8"
Cohesion: 0.21
Nodes (5): AttestationPayload, HmacSha256, issue_dev_attestation(), sign_token(), verify_token()

## Knowledge Gaps
- **36 isolated node(s):** `absen-admin-web`, `In`, `Out`, `Failed`, `Invalid` (+31 more)
  These have ≤1 connection - possible missing edges. (Counts symbols only; 81 node(s) total have ≤1 connection when file, concept and rationale nodes are included.)
- **2 thin communities (<3 nodes) omitted from report** — run `graphify query` to explore isolated nodes.

## Suggested Questions
_Questions this graph is uniquely positioned to answer:_

- **Why does `PolicyViolation` connect `Community 7` to `Community 2`?**
  _High betweenness centrality (0.126) - this node is a cross-community bridge._
- **Are the 4 inferred relationships involving `clock()` (e.g. with `cosine_similarity()` and `verify_face()`) actually correct?**
  _`clock()` has 4 INFERRED edges - model-reasoned connections that need verification._
- **What connects `absen-admin-web`, `In`, `Out` to the rest of the system?**
  _36 weakly-connected nodes found - possible missing edges._
- **Should `Community 0` be split into smaller, more focused modules?**
  _Cohesion score 0.05858585858585859 - nodes in this community are weakly interconnected._
- **Why does `DeviceSignals` connect `Community 2` to `Community 0`, `Community 1`?**
  _High betweenness centrality (0.064) - this node is a cross-community bridge._
- **Are the 4 inferred relationships involving `enroll()` (e.g. with `normalize_embedding()` and `embedding_to_blob()`) actually correct?**
  _`enroll()` has 4 INFERRED edges - model-reasoned connections that need verification._
- **Should `Community 2` be split into smaller, more focused modules?**
  _Cohesion score 0.12612612612612611 - nodes in this community are weakly interconnected._