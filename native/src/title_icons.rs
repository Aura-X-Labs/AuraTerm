//! Monochrome workspace icons, embedded for standalone native builds.
use gpui::{AssetSource, SharedString};
use std::borrow::Cow;

pub struct Icons;

pub fn protocol_icon(protocol: &str) -> &'static str {
    match protocol {
        "local" => "terminal",
        "serial" => "plug",
        "rfc2217" => "antenna",
        "telnet" => "globe",
        "tcp" | "raw-tcp" => "bolt",
        _ => "connect",
    }
}

const PATHS: &[(&str, &str)] = &[
    ("window-minimize", "M4 12h16"),
    ("window-maximize", "M5 5h14v14H5z"),
    ("window-restore", "M4 8h12v12H4z M8 8V4h12v12h-4"),
    ("window-close", "M5 5l14 14M19 5 5 19"),
    ("terminal", "M4 5h16v14H4z M8 9l3 3-3 3 M13 15h3"),
    (
        "globe",
        "M3 12a9 9 0 1 1 18 0 9 9 0 1 1-18 0 M3 12h18 M12 3q-8 9 0 18 8-9 0-18",
    ),
    (
        "plug",
        "M9 3v6m6-6v6 M5 9h14 M7 9v3a5 5 0 0 0 10 0V9 M12 17v4",
    ),
    (
        "antenna",
        "M12 12v9 M9 21h6 M8 6a6 6 0 0 0 0 9 M16 6a6 6 0 0 1 0 9 M5 3a10 10 0 0 0 0 15 M19 3a10 10 0 0 1 0 15 M11 10a1 1 0 1 1 2 0 1 1 0 1 1-2 0",
    ),
    ("bolt", "M14 2L4 14h7l-1 8 10-12h-7z"),
    (
        "tools",
        "M4 7h16q1 0 1 1v11H3V8q0-1 1-1 M8 7V4h8v3 M3 12h18 M8 11v3 M16 11v3",
    ),
    (
        "cloud",
        "M7 19h11a4 4 0 0 0 .7-8A7 7 0 0 0 5 10a4.6 4.6 0 0 0 2 9z",
    ),
    ("folder", "M3 19V5h7l2 3h9v11z"),
    ("upload", "M4 16v4h16v-4M12 15V3m-5 5 5-5 5 5"),
    (
        "sync",
        "M20 5v6h-6M4 19v-6h6M5 9a8 8 0 0 1 15 2M4 13a8 8 0 0 0 15 2",
    ),
    (
        "user",
        "M3 21a9 7 0 0 1 18 0M12 3a4 4 0 1 1 0 8 4 4 0 1 1 0-8",
    ),
    ("log", "M5 3h14v18H5zM8 8h8m-8 4h8m-8 4h5"),
    ("ai", "M12 2Q13 11 22 12Q13 13 12 22Q11 13 2 12Q11 11 12 2Z"),
    ("screen", "M3 4h18v13H3zM12 17v4m-5 0h10"),
    ("return", "M20 5v10H4m6-6-6 6 6 6"),
    ("send", "M3 4l18 8-18 8 3-8z M6 12h15"),
    ("layers", "M3 7l9-4 9 4-9 4z M3 12l9 4 9-4 M3 17l9 4 9-4"),
    ("chevron-up", "M5 15l7-7 7 7"),
    ("chevron-down", "M5 9l7 7 7-7"),
    ("forward", "M9 5l7 7-7 7"),
    ("prompt", "M4 6l6 6-6 6 M12 18h8"),
    ("back", "M15 5l-7 7 7 7"),
    ("add", "M5 12h14 M12 5v14"),
    ("close", "M6 6l12 12 M6 18L18 6"),
    (
        "connect",
        "M9 15l6-6 M10 6l2-2a5.66 5.66 0 0 1 8 8l-2 2 M6 10l-2 2a5.66 5.66 0 0 0 8 8l2-2",
    ),
    (
        "right",
        "M5 4h14q2 0 2 2v12q0 2-2 2H5q-2 0-2-2V6q0-2 2-2z M12 4v16",
    ),
    (
        "down",
        "M5 4h14q2 0 2 2v12q0 2-2 2H5q-2 0-2-2V6q0-2 2-2z M3 12h18",
    ),
    ("find", "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0 M15 15l6 6"),
    (
        "edit-bookmark",
        "M4 16L16 4q2-2 4 0t0 4L8 20l-5 1z M14 6l4 4",
    ),
    (
        "remove-bookmark",
        "M4 6h16 M9 6V3h6v3 M6 6l1 15h10l1-15 M10 10v7 M14 10v7",
    ),
    ("bookmarks", "M6 21V5q0-2 2-2h8q2 0 2 2v16l-6-4z"),
    (
        "settings",
        "M3 7h3m6 0h9 M3 17h9m6 0h3 M12 7a3 3 0 1 1-6 0 3 3 0 1 1 6 0 M18 17a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
    ),
    (
        "more",
        "M5 12a.8.8 0 1 1 1.6 0 .8.8 0 1 1-1.6 0 M11.2 12a.8.8 0 1 1 1.6 0 .8.8 0 1 1-1.6 0 M17.4 12a.8.8 0 1 1 1.6 0 .8.8 0 1 1-1.6 0",
    ),
];

impl AssetSource for Icons {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(PATHS.iter().find(|(name, _)| *name == path).map(|(_, d)| {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="{d}" fill="none" stroke="black" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.8"/></svg>"#);
            Cow::Owned(svg.into_bytes())
        }))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(PATHS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| (*name).into())
            .collect())
    }
}
