//! Lightweight XDG Desktop Portal helpers over `zbus`.
//!
//! Provides OS color-scheme detection (for `Theme::System` on Ubuntu/GNOME)
//! and optional native file/folder picker dialogs with graceful fallback.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static PORTAL_TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_portal_token() -> String {
    let seq = PORTAL_TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("maintainer_{}_{}", std::process::id(), seq)
}

/// Query `org.freedesktop.portal.Settings` for `org.freedesktop.appearance`
/// `color-scheme` (`1` = Prefer Dark, `2` = Prefer Light, `0` = No Preference).
/// Returns `Some(true)` for dark, `Some(false)` for light, or `None` if unavailable.
pub fn detect_system_dark_mode() -> Option<bool> {
    let conn = zbus::blocking::Connection::session().ok()?;
    let proxy = zbus::blocking::Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )
    .ok()?;

    let reply: zbus::zvariant::OwnedValue = proxy
        .call("ReadOne", &("org.freedesktop.appearance", "color-scheme"))
        .ok()?;
    let scheme = u32::try_from(reply).ok()?;
    match scheme {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

fn request_handle_path(unique_name: &str, token: &str) -> String {
    let sender = unique_name.trim_start_matches(':').replace('.', "_");
    format!("/org/freedesktop/portal/desktop/request/{sender}/{token}")
}

fn await_portal_response(
    conn: &zbus::blocking::Connection,
    token: &str,
    invoke: impl FnOnce() -> Option<zbus::zvariant::OwnedObjectPath>,
) -> Option<PathBuf> {
    let unique = conn.unique_name()?.as_str().to_owned();
    let expected_path = request_handle_path(&unique, token);
    let req_proxy = zbus::blocking::Proxy::new(
        conn,
        "org.freedesktop.portal.Desktop",
        expected_path.as_str(),
        "org.freedesktop.portal.Request",
    )
    .ok()?;
    let mut signals = req_proxy.receive_signal("Response").ok()?;

    let actual_path = invoke()?;
    if actual_path.as_str() != expected_path {
        let fallback_proxy = zbus::blocking::Proxy::new(
            conn,
            "org.freedesktop.portal.Desktop",
            actual_path.as_str(),
            "org.freedesktop.portal.Request",
        )
        .ok()?;
        let mut fallback_signals = fallback_proxy.receive_signal("Response").ok()?;
        let signal = fallback_signals.next()?;
        let (response_code, mut results): (u32, HashMap<String, zbus::zvariant::OwnedValue>) =
            signal.body().deserialize().ok()?;
        if response_code != 0 {
            return None;
        }
        let uris: Vec<String> = results.remove("uris")?.try_into().ok()?;
        return file_uri_to_path(&uris.into_iter().next()?);
    }

    let signal = signals.next()?;
    let (response_code, mut results): (u32, HashMap<String, zbus::zvariant::OwnedValue>) =
        signal.body().deserialize().ok()?;
    if response_code != 0 {
        return None;
    }
    let uris_val = results.remove("uris")?;
    let uris: Vec<String> = uris_val.try_into().ok()?;
    let first = uris.into_iter().next()?;
    file_uri_to_path(&first)
}

/// Ask the desktop portal for a folder selection. Returns `None` if cancelled
/// or if the portal is unavailable.
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    let conn = zbus::blocking::Connection::session().ok()?;
    let proxy = zbus::blocking::Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.FileChooser",
    )
    .ok()?;

    let token = next_portal_token();
    await_portal_response(&conn, &token, || {
        let mut options: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
        options.insert("handle_token", zbus::zvariant::Value::from(token.as_str()));
        options.insert("directory", zbus::zvariant::Value::from(true));
        options.insert("modal", zbus::zvariant::Value::from(true));
        proxy.call("OpenFile", &("", title, options)).ok()
    })
}

/// Ask the desktop portal for a save-file path. Returns `None` if cancelled or
/// if the portal is unavailable.
pub fn save_file(title: &str, default_name: &str) -> Option<PathBuf> {
    let conn = zbus::blocking::Connection::session().ok()?;
    let proxy = zbus::blocking::Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.FileChooser",
    )
    .ok()?;

    let token = next_portal_token();
    await_portal_response(&conn, &token, || {
        let mut options: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
        options.insert("handle_token", zbus::zvariant::Value::from(token.as_str()));
        options.insert("current_name", zbus::zvariant::Value::from(default_name));
        options.insert("modal", zbus::zvariant::Value::from(true));
        proxy.call("SaveFile", &("", title, options)).ok()
    })
}

fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let raw = uri.strip_prefix("file://")?;
    let mut decoded = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            decoded.push(val as char);
            i += 3;
            continue;
        }
        decoded.push(bytes[i] as char);
        i += 1;
    }
    Some(PathBuf::from(decoded))
}

#[cfg(test)]
mod tests {
    use super::file_uri_to_path;
    use std::path::PathBuf;

    #[test]
    fn decodes_file_uris_cleanly() {
        assert_eq!(
            file_uri_to_path("file:///home/user/My%20Reports/report.txt"),
            Some(PathBuf::from("/home/user/My Reports/report.txt"))
        );
        assert_eq!(file_uri_to_path("https://example.com"), None);
    }

    #[test]
    fn formats_portal_request_handle_path_from_unique_name() {
        assert_eq!(
            super::request_handle_path(":1.42", "maintainer_abc"),
            "/org/freedesktop/portal/desktop/request/1_42/maintainer_abc"
        );
    }
}
