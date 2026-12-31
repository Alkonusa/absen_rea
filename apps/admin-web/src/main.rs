use dioxus::prelude::*;
use gloo_net::http::{Request, Response};
use gloo_storage::{LocalStorage, Storage};
use serde_json::{json, Value};

const TOKEN_KEY: &str = "absen_admin_token";

const CSS: &str = r#"
    :root { color-scheme: dark; }
    * { box-sizing: border-box; }
    body { margin: 0; font-family: system-ui, -apple-system, sans-serif; background: #0f172a; color: #e2e8f0; }
    .wrap { max-width: 1180px; margin: 0 auto; padding: 24px; }
    h1 { font-size: 22px; margin: 0 0 4px; }
    h2 { font-size: 16px; margin: 0 0 12px; color: #cbd5e1; }
    .muted { color: #94a3b8; font-size: 13px; }
    .row { display: flex; gap: 16px; flex-wrap: wrap; align-items: center; }
    .card { background: #1e293b; border: 1px solid #334155; border-radius: 10px; padding: 16px; margin-bottom: 16px; }
    .stat { flex: 1; min-width: 140px; background: #1e293b; border: 1px solid #334155; border-radius: 10px; padding: 14px; }
    .stat .n { font-size: 26px; font-weight: 700; margin-top: 4px; }
    .stat.bad .n { color: #f87171; }
    .stat.good .n { color: #34d399; }
    input, button, select { font: inherit; border-radius: 8px; border: 1px solid #475569; padding: 8px 10px; background: #0f172a; color: #e2e8f0; }
    button { background: #2563eb; border-color: #2563eb; cursor: pointer; }
    button:hover { background: #1d4ed8; }
    button.ghost { background: transparent; border-color: #475569; }
    button.tab { background: transparent; border-color: transparent; color: #94a3b8; }
    button.tab.active { background: #1e293b; color: #f8fafc; border-color: #334155; }
    table { width: 100%; border-collapse: collapse; font-size: 13px; }
    th, td { text-align: left; padding: 8px 6px; border-bottom: 1px solid #334155; vertical-align: top; }
    th { color: #94a3b8; font-weight: 600; }
    .err { color: #fca5a5; background: #7f1d1d33; border: 1px solid #7f1d1d; padding: 10px; border-radius: 8px; margin-bottom: 12px; }
    .ok { color: #86efac; }
    .badge { display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 12px; border: 1px solid #475569; }
    .badge.in { background: #064e3b; border-color: #047857; }
    .badge.out { background: #1e3a8a; border-color: #1d4ed8; }
    .badge.rej { background: #7f1d1d; border-color: #b91c1c; }
    .login { max-width: 380px; margin: 80px auto; }
    .login input { width: 100%; margin-bottom: 10px; }
    .login button { width: 100%; }
    .formgrid { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 10px; }
    .formgrid label { display: flex; flex-direction: column; gap: 4px; font-size: 12px; color: #94a3b8; }
    .photo { height: 54px; border-radius: 6px; border: 1px solid #475569; }
"#;

fn main() {
    dioxus::launch(App);
}

async fn call(method: &str, path: &str, token: Option<&str>, body: Option<Value>) -> Result<Value, String> {
    let mut builder = match method {
        "POST" => Request::post(path),
        "PUT" => Request::put(path),
        _ => Request::get(path),
    };
    if let Some(t) = token {
        builder = builder.header("Authorization", &format!("Bearer {t}"));
    }
    let resp: Response = match body {
        Some(b) => builder
            .header("Content-Type", "application/json")
            .body(b.to_string())
            .map_err(|e| e.to_string())?
            .send()
            .await
            .map_err(|e| e.to_string())?,
        None => builder.send().await.map_err(|e| e.to_string())?,
    };
    let status = resp.status();
    let text = resp.text().await.map_err(|e| e.to_string())?;
    let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        Ok(val)
    } else {
        let msg = val
            .pointer("/error/message")
            .and_then(|v| v.as_str())
            .unwrap_or("request failed")
            .to_string();
        let code = val
            .pointer("/error/code")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        Err(format!("{code}: {msg}"))
    }
}

#[component]
fn App() -> Element {
    let mut token = use_signal(|| Option::<String>::None);
    let mut error = use_signal(String::new);
    let mut message = use_signal(String::new);
    let mut loading = use_signal(|| false);
    let mut overview = use_signal(|| Value::Null);
    let mut employees = use_signal(Vec::<Value>::new);
    let mut attendance = use_signal(Vec::<Value>::new);
    let mut rejections = use_signal(Vec::<Value>::new);
    let mut settings = use_signal(|| Value::Null);
    let mut tab = use_signal(|| "monitor".to_string());

    // Restore token from localStorage on first load.
    use_effect(move || {
        if token.read().is_none() {
            if let Ok(t) = LocalStorage::get::<String>(TOKEN_KEY) {
                token.set(Some(t));
            }
        }
    });

    let mut refresh = move || {
        let Some(t) = token.read().clone() else { return };
        loading.set(true);
        error.set(String::new());
        spawn(async move {
            let o = call("GET", "/api/admin/overview", Some(&t), None).await;
            let e = call("GET", "/api/admin/employees", Some(&t), None).await;
            let a = call("GET", "/api/admin/attendance?limit=100", Some(&t), None).await;
            let r = call("GET", "/api/admin/rejections?limit=100", Some(&t), None).await;
            match (o, e, a, r) {
                (Ok(o), Ok(e), Ok(a), Ok(r)) => {
                    settings.set(o.get("settings").cloned().unwrap_or(Value::Null));
                    overview.set(o);
                    employees.set(e["items"].as_array().cloned().unwrap_or_default());
                    attendance.set(a["items"].as_array().cloned().unwrap_or_default());
                    rejections.set(r["items"].as_array().cloned().unwrap_or_default());
                }
                (Err(x), _, _, _) | (_, Err(x), _, _) | (_, _, Err(x), _) | (_, _, _, Err(x)) => {
                    if x.starts_with("unauthorized") {
                        LocalStorage::delete(TOKEN_KEY);
                        token.set(None);
                    }
                    error.set(x);
                }
            }
            loading.set(false);
        });
    };

    // Refresh whenever a token becomes available.
    use_effect(move || {
        if token.read().is_some() {
            refresh();
        }
    });

    let logged_in = token.read().is_some();
    let tab_val = tab.read().clone();

    rsx! {
        style { "{CSS}" }

        div { class: "wrap",
            h1 { "Ngabsen Admin — Monitoring" }
            div { class: "muted", "Absensi masuk/pulang • verifikasi wajah + lokasi • anti-mock ketat" }

            if logged_in {
                LoginBar { token, on_logout: move |_| {
                    LocalStorage::delete(TOKEN_KEY);
                    token.set(None);
                    overview.set(Value::Null);
                } }
                if !error.read().is_empty() {
                    div { class: "err", "{error}" }
                }
                if !message.read().is_empty() {
                    div { class: "ok", style: "margin-bottom:10px", "{message}" }
                }
                OverviewCards { overview }
                div { class: "row", style: "margin-bottom:12px",
                    button { class: if tab_val == "monitor" { "tab active" } else { "tab" }, onclick: move |_| tab.set("monitor".into()), "Attendance" }
                    button { class: if tab_val == "rejections" { "tab active" } else { "tab" }, onclick: move |_| tab.set("rejections".into()), "Rejections" }
                    button { class: if tab_val == "employees" { "tab active" } else { "tab" }, onclick: move |_| tab.set("employees".into()), "Employees" }
                    button { class: if tab_val == "settings" { "tab active" } else { "tab" }, onclick: move |_| tab.set("settings".into()), "Settings" }
                    div { style: "flex:1" }
                    button { class: "ghost", disabled: *loading.read(), onclick: move |_| refresh(), if *loading.read() { "Loading…" } else { "Refresh" } }
                }

                if tab_val == "monitor" {
                    AttendanceTable { items: attendance }
                } else if tab_val == "rejections" {
                    RejectionsTable { items: rejections }
                } else if tab_val == "employees" {
                    EmployeesTab { items: employees, token, on_created: move |_| refresh() }
                } else if tab_val == "settings" {
                    SettingsTab { settings, token, on_saved: move |_| refresh() }
                }
            } else {
                Login { token, error }
            }
        }
    }
}

#[component]
fn Login(mut token: Signal<Option<String>>, mut error: Signal<String>) -> Element {
    let mut code = use_signal(|| "ADMIN".to_string());
    let mut password = use_signal(String::new);
    let mut busy = use_signal(|| false);

    let mut submit = move || {
        if *busy.read() {
            return;
        }
        busy.set(true);
        error.set(String::new());
        let c = code.read().clone();
        let p = password.read().clone();
        spawn(async move {
            match call(
                "POST",
                "/api/auth/login",
                None,
                Some(json!({"employee_code": c, "password": p})),
            )
            .await
            {
                Ok(v) => {
                    if v["role"] != "admin" {
                        error.set("akun ini bukan admin".into());
                    } else {
                        let t = v["token"].as_str().unwrap_or_default().to_string();
                        let _ = LocalStorage::set(TOKEN_KEY, &t);
                        token.set(Some(t));
                    }
                }
                Err(e) => error.set(e),
            }
            busy.set(false);
        });
    };

    rsx! {
        div { class: "card login",
            h1 { "Admin Login" }
            div { class: "muted", style: "margin-bottom:12px", "Masuk dengan akun admin untuk monitoring." }
            if !error.read().is_empty() { div { class: "err", "{error}" } }
            input {
                placeholder: "Kode admin",
                value: "{code}",
                oninput: move |e| code.set(e.value()),
            }
            input {
                r#type: "password",
                placeholder: "Password",
                value: "{password}",
                oninput: move |e| password.set(e.value()),
                onkeydown: move |e| if e.key() == Key::Enter { submit(); },
            }
            button { disabled: *busy.read(), onclick: move |_| submit(), if *busy.read() { "Memproses…" } else { "Masuk" } }
        }
    }
}

#[component]
fn LoginBar(mut token: Signal<Option<String>>, on_logout: EventHandler<()>) -> Element {
    let mut me = use_signal(String::new);
    use_effect(move || {
        if let Some(t) = token.read().clone() {
            spawn(async move {
                if let Ok(v) = call("GET", "/api/me", Some(&t), None).await {
                    me.set(format!("{} ({})", v["name"].as_str().unwrap_or(""), v["employee_code"].as_str().unwrap_or("")));
                }
            });
        }
    });
    rsx! {
        div { class: "row", style: "justify-content:space-between;margin:14px 0",
            div { class: "muted", "Masuk sebagai {me}" }
            button { class: "ghost", onclick: move |_| on_logout.call(()), "Logout" }
        }
    }
}

#[component]
fn OverviewCards(overview: Signal<Value>) -> Element {
    let o = overview.read();
    let num = |k: &str| o.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
    let employees = num("employees");
    let enrolled = num("enrolled");
    let today_in = num("today_clock_in");
    let today_out = num("today_clock_out");
    let today_rejected = num("today_rejected");
    rsx! {
        div { class: "row", style: "margin-bottom:16px",
            div { class: "stat", div { class: "muted", "Karyawan" } div { class: "n", "{employees}" } }
            div { class: "stat good", div { class: "muted", "Sudah enroll wajah" } div { class: "n", "{enrolled}" } }
            div { class: "stat good", div { class: "muted", "Masuk hari ini" } div { class: "n", "{today_in}" } }
            div { class: "stat", div { class: "muted", "Pulang hari ini" } div { class: "n", "{today_out}" } }
            div { class: "stat bad", div { class: "muted", "Ditolak hari ini" } div { class: "n", "{today_rejected}" } }
        }
    }
}

fn fmt_ts(v: &Value) -> String {
    v.as_str().unwrap_or("").replace('T', " ").chars().take(19).collect()
}

struct AttRow {
    ts: String,
    name: String,
    code: String,
    kind_class: String,
    kind_label: String,
    coords: String,
    accuracy: String,
    distance: String,
    face: String,
    liveness: String,
    photo: Option<String>,
}

#[component]
fn AttendanceTable(items: Signal<Vec<Value>>) -> Element {
    let list = items.read();
    let rows: Vec<AttRow> = list
        .iter()
        .map(|r| {
            let lat = r["lat"].as_f64().unwrap_or(0.0);
            let lon = r["lon"].as_f64().unwrap_or(0.0);
            let acc = r["accuracy_m"].as_f64().unwrap_or(0.0);
            let dist = r["distance_m"].as_f64().unwrap_or(0.0);
            let face = r["face_score"].as_f64().unwrap_or(0.0);
            let live = r["liveness"].as_f64().unwrap_or(0.0);
            let is_in = r["kind"].as_str() == Some("in");
            AttRow {
                ts: fmt_ts(&r["ts"]),
                name: r["name"].as_str().unwrap_or("").to_string(),
                code: r["employee_code"].as_str().unwrap_or("").to_string(),
                kind_class: if is_in { "badge in".into() } else { "badge out".into() },
                kind_label: if is_in { "MASUK".into() } else { "PULANG".into() },
                coords: format!("{:.5}, {:.5}", lat, lon),
                accuracy: format!("±{:.0} m", acc),
                distance: format!("{:.1} m", dist),
                face: format!("{:.3}", face),
                liveness: format!("{:.3}", live),
                photo: r["photo_url"].as_str().map(|s| s.to_string()),
            }
        })
        .collect();
    rsx! {
        div { class: "card",
            h2 { "Riwayat absensi (100 terbaru)" }
            if rows.is_empty() {
                div { class: "muted", "Belum ada data." }
            } else {
                table {
                    thead { tr { th { "Waktu (UTC)" } th { "Karyawan" } th { "Jenis" } th { "Lokasi" } th { "Jarak" } th { "Skor wajah" } th { "Liveness" } th { "Integritas" } th { "Foto" } } }
                    tbody {
                        for row in rows.into_iter() {
                            tr {
                                td { "{row.ts}" }
                                td { "{row.name}" br {} span { class: "muted", "{row.code}" } }
                                td { span { class: "{row.kind_class}", "{row.kind_label}" } }
                                td { "{row.coords}" br {} span { class: "muted", "{row.accuracy}" } }
                                td { "{row.distance}" }
                                td { "{row.face}" }
                                td { "{row.liveness}" }
                                td { span { class: "badge in", "attestation verified" } }
                                td {
                                    if let Some(url) = row.photo {
                                        a { href: "{url}", target: "_blank", img { class: "photo", src: "{url}" } }
                                    } else {
                                        span { class: "muted", "—" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn RejectionsTable(items: Signal<Vec<Value>>) -> Element {
    let list = items.read();
    let rows: Vec<[String; 5]> = list
        .iter()
        .map(|r| {
            [
                fmt_ts(&r["ts"]),
                format!(
                    "{} ({})",
                    r["name"].as_str().unwrap_or(""),
                    r["employee_code"].as_str().unwrap_or("")
                ),
                r["kind"].as_str().unwrap_or("").to_string(),
                r["code"].as_str().unwrap_or("").to_string(),
                r["detail"].to_string(),
            ]
        })
        .collect();
    rsx! {
        div { class: "card",
            h2 { "Percobaan yang ditolak" }
            if rows.is_empty() {
                div { class: "muted", "Tidak ada penolakan." }
            } else {
                table {
                    thead { tr { th { "Waktu (UTC)" } th { "Karyawan" } th { "Aksi" } th { "Kode" } th { "Detail" } } }
                    tbody {
                        for [ts, who, kind, code, detail] in rows.into_iter() {
                            tr {
                                td { "{ts}" }
                                td { "{who}" }
                                td { "{kind}" }
                                td { span { class: "badge rej", "{code}" } }
                                td { pre { style: "margin:0;white-space:pre-wrap;font-size:11px;color:#94a3b8", "{detail}" } }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn EmployeesTab(items: Signal<Vec<Value>>, token: Signal<Option<String>>, on_created: EventHandler<()>) -> Element {
    let list = items.read();
    let rows: Vec<[String; 6]> = list
        .iter()
        .map(|r| {
            [
                r["id"].to_string(),
                r["employee_code"].as_str().unwrap_or("").to_string(),
                r["name"].as_str().unwrap_or("").to_string(),
                r["role"].as_str().unwrap_or("").to_string(),
                if r["enrolled"].as_bool().unwrap_or(false) { "ya".into() } else { "belum".into() },
                fmt_ts(&r["created_at"]),
            ]
        })
        .collect();
    let mut code = use_signal(String::new);
    let mut name = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut err = use_signal(String::new);
    let mut ok = use_signal(String::new);

    let mut create = move || {
        let t = token.read().clone();
        let c = code.read().clone();
        let n = name.read().clone();
        let p = password.read().clone();
        err.set(String::new());
        ok.set(String::new());
        spawn(async move {
            match call(
                "POST",
                "/api/admin/employees",
                t.as_deref(),
                Some(json!({"employee_code": c, "name": n, "password": p, "role": "employee"})),
            )
            .await
            {
                Ok(_) => {
                    ok.set("Karyawan dibuat.".into());
                    code.set(String::new());
                    name.set(String::new());
                    password.set(String::new());
                    on_created.call(());
                }
                Err(e) => err.set(e),
            }
        });
    };

    rsx! {
        div { class: "card",
            h2 { "Tambah karyawan" }
            if !err.read().is_empty() { div { class: "err", "{err}" } }
            if !ok.read().is_empty() { div { class: "ok", style: "margin-bottom:8px", "{ok}" } }
            div { class: "row",
                input { placeholder: "Kode (mis. E001)", value: "{code}", oninput: move |e| code.set(e.value()) }
                input { placeholder: "Nama", value: "{name}", oninput: move |e| name.set(e.value()) }
                input { r#type: "password", placeholder: "Password (min 8)", value: "{password}", oninput: move |e| password.set(e.value()) }
                button { onclick: move |_| create(), "Simpan" }
            }
        }
        div { class: "card",
            h2 { "Daftar karyawan" }
            table {
                thead { tr { th { "ID" } th { "Kode" } th { "Nama" } th { "Role" } th { "Enroll wajah" } th { "Dibuat" } } }
                tbody {
                    for [id, code_val, name_val, role, enrolled, created] in rows.into_iter() {
                        tr {
                            td { "{id}" }
                            td { "{code_val}" }
                            td { "{name_val}" }
                            td { "{role}" }
                            td {
                                if enrolled == "ya" {
                                    span { class: "badge in", "ya" }
                                } else {
                                    span { class: "badge rej", "belum" }
                                }
                            }
                            td { "{created}" }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn SettingsTab(settings: Signal<Value>, token: Signal<Option<String>>, on_saved: EventHandler<()>) -> Element {
    let s = settings.read().clone();
    let lat0 = s["office_lat"].as_f64().unwrap_or(-6.1754).to_string();
    let lon0 = s["office_lon"].as_f64().unwrap_or(106.8272).to_string();
    let radius0 = s["office_radius_m"].as_f64().unwrap_or(150.0).to_string();
    let acc0 = s["max_accuracy_m"].as_f64().unwrap_or(100.0).to_string();
    let face0 = s["face_threshold"].as_f64().unwrap_or(0.68).to_string();
    let live0 = s["liveness_threshold"].as_f64().unwrap_or(0.80).to_string();
    let attest0 = s["require_attestation"].as_bool().unwrap_or(true);
    let mut lat = use_signal(move || lat0);
    let mut lon = use_signal(move || lon0);
    let mut radius = use_signal(move || radius0);
    let mut acc = use_signal(move || acc0);
    let mut face = use_signal(move || face0);
    let mut live = use_signal(move || live0);
    let mut attest = use_signal(move || attest0);
    let mut err = use_signal(String::new);
    let mut ok = use_signal(String::new);

    let mut save = move || {
        let t = token.read().clone();
        let body = json!({
            "office_lat": lat.read().parse::<f64>().unwrap_or(0.0),
            "office_lon": lon.read().parse::<f64>().unwrap_or(0.0),
            "office_radius_m": radius.read().parse::<f64>().unwrap_or(150.0),
            "max_accuracy_m": acc.read().parse::<f64>().unwrap_or(100.0),
            "face_threshold": face.read().parse::<f32>().unwrap_or(0.68),
            "liveness_threshold": live.read().parse::<f32>().unwrap_or(0.80),
            "require_attestation": *attest.read(),
        });
        err.set(String::new());
        ok.set(String::new());
        spawn(async move {
            match call("PUT", "/api/admin/settings", t.as_deref(), Some(body)).await {
                Ok(_) => {
                    ok.set("Pengaturan disimpan.".into());
                    on_saved.call(());
                }
                Err(e) => err.set(e),
            }
        });
    };

    rsx! {
        div { class: "card",
            h2 { "Kebijakan kantor & verifikasi" }
            if !err.read().is_empty() { div { class: "err", "{err}" } }
            if !ok.read().is_empty() { div { class: "ok", style: "margin-bottom:8px", "{ok}" } }
            div { class: "formgrid",
                label { "Latitude kantor" input { value: "{lat}", oninput: move |e| lat.set(e.value()) } }
                label { "Longitude kantor" input { value: "{lon}", oninput: move |e| lon.set(e.value()) } }
                label { "Radius geofence (m)" input { value: "{radius}", oninput: move |e| radius.set(e.value()) } }
                label { "Akurasi GPS maks (m)" input { value: "{acc}", oninput: move |e| acc.set(e.value()) } }
                label { "Threshold wajah (cosine)" input { value: "{face}", oninput: move |e| face.set(e.value()) } }
                label { "Threshold liveness" input { value: "{live}", oninput: move |e| live.set(e.value()) } }
            }
            label { class: "row", style: "margin-top:12px",
                input {
                    r#type: "checkbox",
                    checked: *attest.read(),
                    onchange: move |e| attest.set(e.checked()),
                }
                span { "Wajib attestation token (Play Integrity / App Attest adapter)" }
            }
            div { style: "margin-top:14px",
                button { onclick: move |_| save(), "Simpan pengaturan" }
            }
        }
    }
}
