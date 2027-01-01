//! GNOME's GSettings backend. Only the manual transport settings and mode are
//! changed. PAC URL, ignore-hosts and HTTP credentials are never read or saved.
use super::Backend;
use anyhow::{Result, ensure};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    ptr,
};

// Group settings belonging to a single endpoint. Each group is applied as
// one delayed GSettings transaction, with manual mode activated last.
const GROUPS: [(&CStr, &[&CStr]); 5] = [
    (
        c"org.gnome.system.proxy.http",
        &[c"host", c"port", c"use-authentication"],
    ),
    (c"org.gnome.system.proxy.https", &[c"host", c"port"]),
    (c"org.gnome.system.proxy.socks", &[c"host", c"port"]),
    (c"org.gnome.system.proxy.ftp", &[c"host"]),
    (c"org.gnome.system.proxy", &[c"use-same-proxy", c"mode"]),
];

// None means the user did not override the schema default. Resetting such a
// key on exit preserves the user's ability to inherit future default changes.
type Values = [Option<String>; 10];

pub(super) struct Desktop;

pub(super) fn https_proxy() -> Option<String> {
    let proxy = Settings::new(c"org.gnome.system.proxy", &[c"mode"]).ok()?;
    if proxy.string(c"mode")? != "manual" {
        return None;
    }
    // The HTTPS entry denotes the destination protocol. GNOME's HTTP
    // proxy handles HTTPS destinations via CONNECT.
    endpoint(c"org.gnome.system.proxy.https", "http")
        .or_else(|| endpoint(c"org.gnome.system.proxy.http", "http"))
        .or_else(|| endpoint(c"org.gnome.system.proxy.socks", "socks5h"))
}

fn endpoint(schema: &CStr, scheme: &str) -> Option<String> {
    let settings = Settings::new(schema, &[c"host", c"port"]).ok()?;
    let host = settings.string(c"host")?;
    let host = host
        .parse::<std::net::Ipv6Addr>()
        .map(url::Host::Ipv6)
        .or_else(|_| url::Host::parse(&host))
        .ok()?;
    // SAFETY: the checked port key is an integer in all three schemas.
    let port = unsafe { g_settings_get_int(settings.0, c"port".as_ptr()) };
    let port = std::num::NonZeroU16::new(port.try_into().ok()?)?;
    Some(format!("{scheme}://{host}:{port}"))
}

impl Backend for Desktop {
    type Settings = Values;

    fn local(http: u16, socks: u16) -> Values {
        let host = "'127.0.0.1'".to_string();
        [
            host.clone(),
            http.to_string(),
            "false".into(),
            host.clone(),
            http.to_string(),
            host,
            socks.to_string(),
            "''".into(), // no FTP override, let GNOME use SOCKS
            "false".into(),
            "'manual'".into(),
        ]
        .map(Some)
    }

    fn read(&self) -> Result<Values> {
        let mut values = Values::default();
        let mut iter = values.iter_mut();
        for (schema, keys) in GROUPS {
            let settings = Settings::new(schema, keys)?;
            for key in keys {
                *iter.next().unwrap() = settings.read(key);
            }
        }
        Ok(values)
    }

    fn write(&self, from: &Values, to: &Values) -> Result<()> {
        let mut staged = Vec::new();
        let mut offset = 0;
        for (schema, keys) in GROUPS {
            let settings = Settings::new(schema, keys)?;
            for key in keys {
                if from[offset] != to[offset] {
                    settings.stage(key, to[offset].as_deref())?;
                }
                offset += 1;
            }
            staged.push(settings);
        }
        // SAFETY: each object is a live, delay-enabled GSettings instance.
        // Drop without apply on any staging error leaves every key untouched.
        unsafe {
            for settings in &staged {
                g_settings_apply(settings.0);
            }
            g_settings_sync();
        }
        Ok(())
    }

    fn restore_plan(before: &Values, local: &Values, current: &Values) -> Values {
        let mut plan = current.clone();
        let mut offset = 0;
        for (_, keys) in GROUPS {
            let group = offset..offset + keys.len();
            // Never combine a newly edited server with an old port or with
            // credentials from the old server. Other endpoints are independent.
            if current[group.clone()] == local[group.clone()] {
                plan[group.clone()].clone_from_slice(&before[group]);
            }
            offset += keys.len();
        }
        plan
    }
}

type Handle = *mut c_void;
type Text = *const c_char;

#[link(name = "gio-2.0")]
unsafe extern "C" {
    #[cfg(test)]
    fn g_memory_settings_backend_new() -> Handle;
    #[cfg(test)]
    fn g_io_extension_point_register(name: Text) -> Handle;
    fn g_settings_schema_source_get_default() -> Handle;
    fn g_settings_schema_source_lookup(source: Handle, id: Text, recursive: i32) -> Handle;
    fn g_settings_schema_has_key(schema: Handle, key: Text) -> i32;
    fn g_settings_schema_unref(schema: Handle);
    fn g_settings_new_full(schema: Handle, backend: Handle, path: Text) -> Handle;
    fn g_settings_get_user_value(settings: Handle, key: Text) -> Handle;
    fn g_settings_get_value(settings: Handle, key: Text) -> Handle;
    fn g_settings_get_string(settings: Handle, key: Text) -> *mut c_char;
    fn g_settings_get_int(settings: Handle, key: Text) -> i32;
    fn g_settings_set_value(settings: Handle, key: Text, value: Handle) -> i32;
    fn g_settings_is_writable(settings: Handle, key: Text) -> i32;
    fn g_settings_reset(settings: Handle, key: Text);
    fn g_settings_delay(settings: Handle);
    fn g_settings_apply(settings: Handle);
    fn g_settings_sync();
}

#[link(name = "glib-2.0")]
unsafe extern "C" {
    fn g_variant_parse(
        kind: Handle,
        text: Text,
        end: Text,
        at: *mut Text,
        err: *mut Handle,
    ) -> Handle;
    fn g_variant_get_type(value: Handle) -> Handle;
    fn g_variant_print(value: Handle, annotate: i32) -> *mut c_char;
    fn g_variant_unref(value: Handle);
    fn g_free(data: Handle);
}

#[link(name = "gobject-2.0")]
unsafe extern "C" {
    fn g_object_unref(object: Handle);
}

struct Settings(Handle);

// Unit tests always inject a private backend. Do not rely on an
// environment variable or the user's session bus for isolation.
#[cfg(test)]
fn test_backend() -> Handle {
    thread_local! {
        // SAFETY: the returned backend is an owned GObject. The thread-local
        // owner keeps it alive until after the test's Settings objects drop.
        static MEMORY: Settings = Settings(unsafe {
            g_io_extension_point_register(c"gsettings-backend".as_ptr());
            g_memory_settings_backend_new()
        });
    }
    let backend = MEMORY.with(|instance| instance.0);
    assert!(!backend.is_null());
    backend
}

impl Settings {
    fn new(id: &CStr, keys: &[&CStr]) -> Result<Self> {
        // SAFETY: never call g_settings_new on missing schemas (GLib aborts).
        // The source is borrowed, lookup returns an owned schema and new_full
        // takes its own reference. All IDs and keys are static C strings.
        unsafe {
            let source = g_settings_schema_source_get_default();
            ensure!(!source.is_null(), "找不到 GNOME 设置服务");
            let schema = g_settings_schema_source_lookup(source, id.as_ptr(), 1);
            ensure!(!schema.is_null(), "请安装 gsettings-desktop-schemas");
            let valid = keys
                .iter()
                .all(|k| g_settings_schema_has_key(schema, k.as_ptr()) != 0);
            #[cfg(not(test))]
            let backend = ptr::null_mut();
            #[cfg(test)]
            let backend = test_backend();
            let object = g_settings_new_full(schema, backend, ptr::null());
            g_settings_schema_unref(schema);
            ensure!(!object.is_null(), "无法访问 GNOME 代理配置");
            let settings = Self(object);
            ensure!(valid, "GNOME 代理设置不完整");
            g_settings_delay(object);
            Ok(settings)
        }
    }

    // Discovery needs effective values, including defaults and system policy.
    // The restoration journal below deliberately reads only user overrides.
    fn string(&self, key: &CStr) -> Option<String> {
        // SAFETY: mode and host are checked string keys. Copy the returned
        // string before releasing it with GLib's allocator.
        unsafe {
            let text = g_settings_get_string(self.0, key.as_ptr());
            if text.is_null() {
                return None;
            }
            let copy = CStr::from_ptr(text).to_str().ok().map(str::to_owned);
            g_free(text.cast());
            copy
        }
    }

    fn read(&self, key: &CStr) -> Option<String> {
        // SAFETY: keys are checked by new(). The returned variant and printed
        // string are owned here and released after copying the UTF-8 text.
        unsafe {
            let value = g_settings_get_user_value(self.0, key.as_ptr());
            if value.is_null() {
                return None;
            }
            let text = g_variant_print(value, 0);
            let copy = CStr::from_ptr(text).to_string_lossy().into_owned();
            g_free(text.cast());
            g_variant_unref(value);
            Some(copy)
        }
    }

    fn stage(&self, key: &CStr, target: Option<&str>) -> Result<()> {
        let key = key.as_ptr();
        // SAFETY: the current variant owns the type passed to g_variant_parse.
        // Parsing with that exact type prevents passing malformed journal data
        // to g_settings_set_value. Parsing returns a non-floating reference.
        unsafe {
            ensure!(
                g_settings_is_writable(self.0, key) != 0,
                "GNOME 代理设置已锁定"
            );
            let Some(text) = target else {
                g_settings_reset(self.0, key);
                return Ok(());
            };
            let data = CString::new(text)?;
            let current = g_settings_get_value(self.0, key);
            ensure!(!current.is_null(), "无法读取 GNOME 代理设置");
            let value = g_variant_parse(
                g_variant_get_type(current),
                data.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            g_variant_unref(current);
            ensure!(!value.is_null(), "GNOME 代理恢复记录格式错误");
            let success = g_settings_set_value(self.0, key, value);
            g_variant_unref(value);
            ensure!(success != 0, "无法写入 GNOME 代理设置");
        }
        Ok(())
    }
}

impl Drop for Settings {
    fn drop(&mut self) {
        // SAFETY: this is the sole owned reference from g_settings_new_full.
        unsafe { g_object_unref(self.0) };
    }
}

#[cfg(test)]
#[test]
fn discover_only_active_manual_endpoints() -> Result<()> {
    if !std::path::Path::new("/usr/share/glib-2.0/schemas/org.gnome.system.proxy.gschema.xml")
        .is_file()
    {
        return Ok(());
    }
    let mut values = Desktop::local(8090, 1080);
    values[3] = Some("'::1'".into());
    Desktop.write(&Desktop.read()?, &values)?;
    assert_eq!(https_proxy().as_deref(), Some("http://[::1]:8090"));
    values[3] = Some("''".into());
    Desktop.write(&Desktop.read()?, &values)?;
    assert_eq!(https_proxy().as_deref(), Some("http://127.0.0.1:8090"));
    values[0] = Some("''".into());
    Desktop.write(&Desktop.read()?, &values)?;
    assert_eq!(https_proxy().as_deref(), Some("socks5h://127.0.0.1:1080"));
    values[9] = Some("'auto'".into());
    Desktop.write(&Desktop.read()?, &values)?;
    assert_eq!(https_proxy(), None);
    assert_eq!(Desktop.read()?, values);
    Ok(())
}
