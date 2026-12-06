//! Backend tests. Commands that only need `State<AppState>` are driven against a
//! mock Tauri app with a throw-away data directory; pure helpers are tested directly.

use super::*;
use tauri::test::{mock_app, MockRuntime};

struct TestApp {
    app: tauri::App<MockRuntime>,
    root: PathBuf,
}

impl TestApp {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("ezprofile-test-{}", Uuid::new_v4()));
        let db_path = root.join("ezprofile.db");
        for d in ["profiles", "browsers", "extensions"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        init_database(&db_path).unwrap();
        let app = mock_app();
        app.manage(AppState {
            db_path,
            profiles_dir: root.join("profiles"),
            browsers_dir: root.join("browsers"),
            extensions_dir: root.join("extensions"),
            processes: ProcessRegistry::default(),
        });
        Self { app, root }
    }
    fn state(&self) -> State<'_, AppState> {
        self.app.state::<AppState>()
    }
}

impl Drop for TestApp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn new_profile(name: &str) -> CreateProfileInput {
    serde_json::from_value(json!({ "name": name })).unwrap()
}

// ─── Profiles ────────────────────────────────────────────────────────────────

#[test]
fn profile_crud_roundtrip() {
    let t = TestApp::new();
    assert!(profile_get_all(t.state()).unwrap().is_empty());

    let p = profile_create(t.state(), serde_json::from_value(json!({
        "name": "Alpha", "group_name": "work", "proxy_type": "http", "proxy_host": "1.2.3.4",
        "proxy_port": 8080, "proxy_user": "u", "proxy_pass": "p", "proxy_enabled": 1,
        "notes": "n", "startup_url": "https://example.com"
    })).unwrap()).unwrap();
    assert_eq!(p.name, "Alpha");
    assert_eq!(p.proxy_port, Some(8080));
    assert_eq!(p.proxy_enabled, 1);
    assert!(!p.has_password);
    assert!(Path::new(&p.user_data_dir).is_dir());
    assert!(Path::new(&p.user_data_dir).starts_with(t.root.join("profiles")));

    let updated = profile_update(t.state(), p.id.clone(), serde_json::from_value(json!({
        "name": "Beta", "notes": "changed"
    })).unwrap()).unwrap();
    assert_eq!(updated.name, "Beta");
    assert_eq!(updated.notes.as_deref(), Some("changed"));
    assert_eq!(updated.proxy_host.as_deref(), Some("1.2.3.4"), "untouched fields must survive an update");

    let all = profile_get_all(t.state()).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].name, "Beta");

    profile_delete(t.state(), p.id.clone()).unwrap();
    assert!(profile_get_all(t.state()).unwrap().is_empty());
    assert!(!Path::new(&p.user_data_dir).exists(), "profile directory must be removed");
}

#[test]
fn profile_batch_update_clone_and_delete_many() {
    let t = TestApp::new();
    let a = profile_create(t.state(), new_profile("A")).unwrap();
    let b = profile_create(t.state(), new_profile("B")).unwrap();
    fs::write(Path::new(&a.user_data_dir).join("marker.txt"), b"hello").unwrap();

    profile_update_batch(t.state(), vec![a.id.clone(), b.id.clone()],
        serde_json::from_value(json!({ "group_name": "team" })).unwrap()).unwrap();
    for p in profile_get_all(t.state()).unwrap() {
        assert_eq!(p.group_name.as_deref(), Some("team"));
    }

    let c = profile_clone(t.state(), a.id.clone()).unwrap();
    assert_ne!(c.id, a.id);
    assert_ne!(c.user_data_dir, a.user_data_dir);
    assert_eq!(fs::read(Path::new(&c.user_data_dir).join("marker.txt")).unwrap(), b"hello");
    assert_eq!(profile_get_all(t.state()).unwrap().len(), 3);

    profile_delete_many(t.state(), vec![a.id, b.id, c.id]).unwrap();
    assert!(profile_get_all(t.state()).unwrap().is_empty());
}

#[test]
fn profile_password_lifecycle() {
    let t = TestApp::new();
    let p = profile_create(t.state(), new_profile("Locked")).unwrap();

    profile_set_password(t.state(), p.id.clone(), "s3cret".into()).unwrap();
    assert!(profile_get_all(t.state()).unwrap()[0].has_password);
    assert!(profile_verify_password(t.state(), p.id.clone(), "s3cret".into()).unwrap());
    assert!(!profile_verify_password(t.state(), p.id.clone(), "wrong".into()).unwrap());

    assert!(profile_remove_password(t.state(), p.id.clone(), "wrong".into()).is_err(),
        "removing a password needs the current password");
    assert!(profile_get_all(t.state()).unwrap()[0].has_password);
    profile_remove_password(t.state(), p.id.clone(), "s3cret".into()).unwrap();
    assert!(!profile_get_all(t.state()).unwrap()[0].has_password);
}

#[test]
fn cloak_profile_gets_a_seed() {
    let t = TestApp::new();
    let p = profile_create(t.state(), serde_json::from_value(json!({
        "name": "Cloak", "browser_version": "CloakBrowser-1.0"
    })).unwrap()).unwrap();
    let flags: Value = serde_json::from_str(p.fingerprint_flags.as_deref().unwrap()).unwrap();
    assert!(flags["seed"].as_str().is_some_and(|s| !s.is_empty()));
}

#[test]
fn profile_ids_cannot_escape_the_profiles_dir() {
    let t = TestApp::new();
    let victim = t.root.join("victim");
    fs::create_dir_all(&victim).unwrap();
    fs::write(victim.join("keep.txt"), b"x").unwrap();

    for bad in ["../victim", victim.to_str().unwrap(), "a/b", "..", "", "a\\b"] {
        let res = profile_create(t.state(), serde_json::from_value(json!({ "name": "x", "id": bad })).unwrap());
        assert!(res.is_err(), "id {bad:?} must be rejected");
    }
    assert!(profile_get_all(t.state()).unwrap().is_empty());
    assert!(victim.join("keep.txt").exists());

    assert!(is_safe_id("3f2b8c1e-7a55-4d0e-9d6b-0a4e1a2b3c4d"));
    assert!(is_safe_id("mock_1-2"));
    assert!(!is_safe_id(&"a".repeat(129)));
}

// ─── Proxies / groups ────────────────────────────────────────────────────────

#[test]
fn proxy_crud() {
    let t = TestApp::new();
    let p = proxy_create(t.state(), serde_json::from_value(json!({
        "name": "P1", "type": "socks5", "host": "10.0.0.1", "port": 1080,
        "username": "user", "password": "pass", "country_code": "VN", "country_name": "Vietnam"
    })).unwrap()).unwrap();
    assert_eq!((p.proxy_type.as_str(), p.port), ("socks5", 1080));
    assert_eq!(p.country_code.as_deref(), Some("VN"));

    let u = proxy_update(t.state(), p.id.clone(),
        serde_json::from_value(json!({ "host": "10.0.0.2", "port": 9999 })).unwrap()).unwrap();
    assert_eq!((u.host.as_str(), u.port), ("10.0.0.2", 9999));
    assert_eq!(u.username.as_deref(), Some("user"), "untouched fields must survive an update");

    proxy_delete(t.state(), p.id.clone()).unwrap();
    let left: i64 = conn(&t.state()).unwrap()
        .query_row("SELECT COUNT(*) FROM proxies", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0);
}

#[test]
fn group_crud() {
    let t = TestApp::new();
    let before = group_get_all(t.state()).unwrap().len();
    group_create(t.state(), "Team X".into(), "#ff0000".into()).unwrap();
    let groups = group_get_all(t.state()).unwrap();
    assert_eq!(groups.len(), before + 1);
    let g = groups.iter().find(|g| g.name == "Team X").unwrap();
    assert_eq!(g.color, "#ff0000");
    group_delete(t.state(), g.id.clone()).unwrap();
    assert_eq!(group_get_all(t.state()).unwrap().len(), before);
}

// ─── Settings / sync settings ────────────────────────────────────────────────

#[test]
fn settings_roundtrip() {
    let t = TestApp::new();
    assert!(settings_get_check_update_on_startup(t.state()).unwrap(), "defaults to on");
    settings_set_check_update_on_startup(t.state(), false).unwrap();
    assert!(!settings_get_check_update_on_startup(t.state()).unwrap());

    assert!(!settings_get_include_prerelease_updates(t.state()).unwrap(), "defaults to off");
    settings_set_include_prerelease_updates(t.state(), true).unwrap();
    assert!(settings_get_include_prerelease_updates(t.state()).unwrap());

    settings_set_chrome_path(t.state(), "/opt/chrome/chrome".into()).unwrap();
    assert_eq!(settings_get_chrome_path(t.state()).unwrap(), "/opt/chrome/chrome");

    assert_eq!(browser_get_default(t.state()).unwrap(), "system");
    browser_set_default(t.state(), "126.0.1".into()).unwrap();
    assert_eq!(browser_get_default(t.state()).unwrap(), "126.0.1");
    assert!(browser_get_installed(t.state()).unwrap().is_empty());
}

#[test]
fn sync_settings_and_passphrase() {
    let t = TestApp::new();
    sync_set_provider(t.state(), "googledrive".into()).unwrap();
    sync_save_google_client_id(t.state(), "cid".into()).unwrap();
    sync_save_google_client_secret(t.state(), "csecret".into()).unwrap();
    sync_set_max_backups(t.state(), 7).unwrap();
    sync_set_auto_sync_on_close(t.state(), true).unwrap();
    sync_save_s3_config(t.state(), json!({
        "accessKeyId": "AKIA", "secretAccessKey": "s3-secret", "bucket": "b", "region": "auto", "endpoint": "https://s3.example.com"
    })).unwrap();

    let s = sync_get_settings(t.state()).unwrap();
    assert_eq!(s["provider"], json!("googledrive"));
    assert_eq!(s["syncMaxBackups"], json!(7));
    assert_eq!(s["autoSyncOnClose"], json!(true));
    assert_eq!(s["gdrive"]["hasSecret"], json!(true));
    assert_eq!(s["gdrive"]["connected"], json!(false));
    assert_eq!(s["s3"]["hasSecret"], json!(true));
    assert_eq!(s["s3"]["bucket"], json!("b"));
    let sent = s.to_string();
    assert!(!sent.contains("csecret") && !sent.contains("s3-secret"), "secrets must not be sent back to the UI");

    // Re-saving the form without retyping the secret keeps the stored one.
    sync_save_s3_config(t.state(), json!({
        "accessKeyId": "AKIA", "secretAccessKey": "", "bucket": "b2", "region": "auto", "endpoint": "https://s3.example.com"
    })).unwrap();
    let cfg = crate::s3::load_s3_config(&conn(&t.state()).unwrap()).unwrap();
    assert_eq!(cfg.secret_access_key, "s3-secret");
    assert_eq!(cfg.bucket, "b2");

    // "Disconnect" stores an empty token and must read as disconnected.
    set_setting(&conn(&t.state()).unwrap(), "gdrive_refresh_token", "tok").unwrap();
    assert_eq!(sync_get_google_auth_status(t.state()).unwrap()["connected"], json!(true));
    sync_revoke_google(t.state()).unwrap();
    assert_eq!(sync_get_google_auth_status(t.state()).unwrap()["connected"], json!(false));
    assert_eq!(sync_get_settings(t.state()).unwrap()["gdrive"]["connected"], json!(false));

    assert!(!sync_has_passphrase(t.state()).unwrap());
    sync_set_passphrase(t.state(), "pass-one".into(), Some("hint".into())).unwrap();
    assert!(sync_has_passphrase(t.state()).unwrap());
    let wrong = sync_change_passphrase(t.state(), "nope".into(), "pass-two".into(), None).unwrap();
    assert_eq!(wrong["success"], json!(false));
    let ok = sync_change_passphrase(t.state(), "pass-one".into(), "pass-two".into(), None).unwrap();
    assert_eq!(ok["success"], json!(true));
    sync_clear_passphrase(t.state()).unwrap();
    assert!(!sync_has_passphrase(t.state()).unwrap());
    assert_eq!(sync_get_settings(t.state()).unwrap()["hasPassphrase"], json!(false));

    assert!(sync_get_sync_log(t.state(), None).unwrap().is_empty());
}

#[test]
fn extension_assignment_tables() {
    let t = TestApp::new();
    assert!(extension_get_all(t.state()).unwrap().is_empty());
    let p = profile_create(t.state(), new_profile("Ext")).unwrap();
    let ext_dir = t.root.join("extensions").join("e1");
    fs::create_dir_all(&ext_dir).unwrap();
    conn(&t.state()).unwrap().execute(
        "INSERT INTO extensions (id, name, ext_dir) VALUES ('e1', 'Demo', ?)",
        [ext_dir.to_string_lossy().to_string()]).unwrap();

    extension_add_to_profiles(t.state(), "e1".into(), vec![p.id.clone()]).unwrap();
    let assigned = extension_get_profile_extensions(t.state(), p.id.clone()).unwrap();
    assert_eq!(assigned.len(), 1);
    assert_eq!(extension_get_all(t.state()).unwrap()[0].profile_count, 1);

    extension_set_profile_extensions(t.state(), vec![p.id.clone()], vec![]).unwrap();
    assert!(extension_get_profile_extensions(t.state(), p.id.clone()).unwrap().is_empty());

    let renamed = extension_update(t.state(), "e1".into(), json!({ "name": "Renamed" })).unwrap();
    assert_eq!(renamed.name, "Renamed");
    extension_delete(t.state(), "e1".into()).unwrap();
    assert!(extension_get_all(t.state()).unwrap().is_empty());
}

// ─── Archives ────────────────────────────────────────────────────────────────

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ezprofile-test-{}-{}", name, Uuid::new_v4()));
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn zip_dir_roundtrip() {
    let root = scratch("zip");
    let src = root.join("src");
    fs::create_dir_all(src.join("Default/nested")).unwrap();
    fs::write(src.join("Default/Preferences"), b"{\"a\":1}").unwrap();
    fs::write(src.join("Default/nested/deep.bin"), vec![7u8; 70_000]).unwrap();

    let archive = root.join("out.zip");
    zip_dir(&src, &archive).unwrap();
    let dst = root.join("dst");
    unzip_dir(&archive, &dst).unwrap();

    assert_eq!(fs::read(dst.join("Default/Preferences")).unwrap(), b"{\"a\":1}");
    assert_eq!(fs::read(dst.join("Default/nested/deep.bin")).unwrap(), vec![7u8; 70_000]);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn unzip_rejects_paths_escaping_the_destination() {
    let root = scratch("slip");
    for evil in ["../escaped.txt", "a/../../escaped.txt", "/abs-escaped.txt"] {
        let archive = root.join("evil.zip");
        let mut zw = ZipWriter::new(fs::File::create(&archive).unwrap());
        zw.start_file("ok.txt", SimpleFileOptions::default()).unwrap();
        zw.write_all(b"fine").unwrap();
        zw.start_file(evil, SimpleFileOptions::default()).unwrap();
        zw.write_all(b"pwned").unwrap();
        zw.finish().unwrap();

        let dst = root.join("dst");
        let res = unzip_dir(&archive, &dst);
        assert!(!root.join("escaped.txt").exists(), "{evil:?} escaped the destination");
        assert!(!Path::new("/abs-escaped.txt").exists());
        // Either the entry is refused outright or it was confined below dst.
        if res.is_ok() {
            let confined = WalkDir::new(&dst).into_iter().filter_map(Result::ok)
                .all(|e| e.path().starts_with(&dst));
            assert!(confined);
        }
        let _ = fs::remove_dir_all(&dst);
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn unzip_keeps_exec_bit_but_drops_setuid() {
    use std::os::unix::fs::PermissionsExt;
    let root = scratch("mode");
    let archive = root.join("m.zip");
    let mut zw = ZipWriter::new(fs::File::create(&archive).unwrap());
    zw.start_file("chrome", SimpleFileOptions::default().unix_permissions(0o4755)).unwrap();
    zw.write_all(b"#!/bin/sh\n").unwrap();
    zw.finish().unwrap();

    unzip_dir(&archive, &root.join("dst")).unwrap();
    let mode = fs::metadata(root.join("dst/chrome")).unwrap().permissions().mode();
    assert_eq!(mode & 0o111, 0o111, "executable bit must be preserved");
    assert_eq!(mode & 0o7000, 0, "setuid/setgid/sticky must be stripped");
    fs::remove_dir_all(root).unwrap();
}

// ─── Crypto ──────────────────────────────────────────────────────────────────

#[test]
fn ezpsync_roundtrip_and_wrong_passphrase() {
    let payload = b"PK\x03\x04 pretend this is a zip".to_vec();
    let key = sha2_digest("correct horse");
    let blob = write_ezpsync(&payload, &key, "pid-1", "My Profile").unwrap();
    assert_eq!(&blob[0..4], b"EZPS");
    assert!(!blob.windows(payload.len()).any(|w| w == payload.as_slice()), "payload must be encrypted");

    let (plain, meta) = read_ezpsync(&blob, &key).unwrap();
    assert_eq!(plain, payload);
    assert_eq!(meta["profileId"], json!("pid-1"));
    assert_eq!(meta["profileName"], json!("My Profile"));

    assert!(read_ezpsync(&blob, &sha2_digest("wrong")).is_err());
    let mut tampered = blob.clone();
    *tampered.last_mut().unwrap() ^= 0xff;
    assert!(read_ezpsync(&tampered, &key).is_err(), "tampering must fail authentication");
}

#[test]
fn backend_encrypt_roundtrip() {
    let key = sha2_digest("k");
    let a = backend_encrypt("secret text", &key).unwrap();
    let b = backend_encrypt("secret text", &key).unwrap();
    assert_ne!(a, b, "nonce must be random per message");
    assert_eq!(backend_decrypt(&a, &key).unwrap(), b"secret text");
    assert!(backend_decrypt(&a, &sha2_digest("other")).is_err());
    assert!(backend_decrypt(&[1, 2, 3], &key).is_err());
}

#[test]
fn hardware_seed_is_deterministic() {
    assert_eq!(djb2_hash("abc"), djb2_hash("abc"));
    assert_ne!(djb2_hash("abc"), djb2_hash("abd"));
    let a = resolve_hardware_from_seed("12345", "").map(|p| p as *const _);
    let b = resolve_hardware_from_seed("12345", "").map(|p| p as *const _);
    assert_eq!(a, b);
}

// ─── Misc commands ───────────────────────────────────────────────────────────

#[test]
fn open_external_only_accepts_web_links() {
    for bad in ["file:///etc/passwd", "/usr/bin/xterm", "javascript:alert(1)", "smb://host/share", "  FILE:///x"] {
        let res = tauri::async_runtime::block_on(app_open_external(bad.into()));
        assert!(res.is_err(), "{bad:?} must be refused");
    }
}

#[test]
fn platform_is_reported() {
    assert_eq!(app_get_platform().unwrap(), std::env::consts::OS);
}
