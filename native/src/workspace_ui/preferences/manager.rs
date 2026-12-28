use super::*;
use controls::{actions, header, input, note, toggle};
#[cfg(feature = "workflows")]
use std::collections::BTreeMap;
use std::io::Write;

#[cfg(feature = "workflows")]
pub(super) fn session(b: &Value) -> &Value {
    if b["sshConfig"].is_object() {
        &b["sshConfig"]
    } else {
        b
    }
}
#[cfg(feature = "workflows")]
fn scope(h: &Value) -> String {
    format!(
        "{}:{}",
        h["host"].as_str().unwrap_or_default(),
        h["port"].as_u64().unwrap_or(22)
    )
}

impl Dialog {
    pub(super) fn books(&self) -> &[Value] {
        self.data["books"].as_array().unwrap()
    }
    pub(super) fn matches(&self, cx: &App) -> Vec<usize> {
        let q = self.search.read(cx).text.trim().to_lowercase();
        let mut rows: Vec<_> = self
            .books()
            .iter()
            .enumerate()
            .filter(|(_, b)| {
                q.is_empty()
                    || ["name", "host", "user", "group", "protocol", "portName"]
                        .iter()
                        .any(|k| {
                            b[*k]
                                .as_str()
                                .is_some_and(|s| s.to_lowercase().contains(&q))
                        })
            })
            .map(|(i, _)| i)
            .collect();
        rows.sort_by_key(|&i| {
            let b = &self.books()[i];
            (
                b["pinned"] != true,
                b["group"].as_str().unwrap_or(""),
                b["name"].as_str().unwrap_or(""),
            )
        });
        rows
    }
    pub(super) fn book_rows(&self) -> Vec<Row> {
        if !self.checked.is_empty() {
            return vec![
                header("Selected bookmarks"),
                note(&self.checked.len().to_string()),
                input("Target group", "/moveGroup"),
                note("Leave blank to move out of the group"),
                actions(vec![
                    ("Move", Edit::MoveGroup, true),
                    ("Duplicate", Edit::Duplicate, false),
                    ("Export selected", Edit::Export, false),
                    (
                        if self.confirm {
                            "Confirm deletion"
                        } else {
                            "Remove"
                        },
                        Edit::Delete,
                        false,
                    ),
                ]),
            ];
        }
        let i = self.selected;
        let Some(b) = self.books().get(i) else {
            return vec![
                header("No bookmarks yet"),
                note("Add the current session or import bookmarks."),
            ];
        };
        let path = |k: &str| format!("/books/{i}/{k}");
        let protocol = b["protocol"].as_str().unwrap_or("ssh");
        let mut rows = vec![
            header(&protocol.to_uppercase()),
            input("Name", &path("name")),
            input("Group", &path("group")),
            toggle("Pinned", &path("pinned")),
        ];
        if protocol == "serial" {
            rows.extend([
                input("Serial port", &path("portName")),
                input("Baud rate", &path("baudRate")),
            ]);
        } else if protocol != "local" {
            rows.extend([
                input("Hostname or IP address", &path("host")),
                input("Port", &path("port")),
            ]);
        }
        if protocol == "ssh" {
            rows.extend([
                input("Username", &path("user")),
                #[cfg(feature = "workflows")]
                Row {
                    label: "SSH password".into(),
                    control: Control::Password,
                },
                input("Host fingerprint", &path("hostFingerprint")),
                toggle("Auto reconnect", &path("autoReconnect")),
                note("Changing the destination clears the saved fingerprint."),
            ]);
        }
        rows.push(actions(vec![
            ("Save and connect", Edit::Connect(i), true),
            ("Duplicate", Edit::Duplicate, false),
            (
                if self.confirm {
                    "Confirm deletion"
                } else {
                    "Remove"
                },
                Edit::Delete,
                false,
            ),
        ]));
        rows
    }
    pub(super) fn validate_books(&mut self) -> Result<(), String> {
        for b in self.data["books"].as_array_mut().unwrap() {
            let old = self.initial.iter().find(|v| v["id"] == b["id"]);
            if old == Some(b) {
                continue;
            }
            if b["name"].as_str().is_none_or(|v| v.trim().is_empty()) {
                return Err("Enter a bookmark name".into());
            }
            if b["protocol"].is_null() {
                b["protocol"] = json!("ssh")
            }
            if let Some(old) = old {
                if b["protocol"] == "ssh"
                    && ["host", "port", "user"].iter().any(|k| b[*k] != old[*k])
                {
                    b["hostFingerprint"] = json!("");
                    b["skipLegacyLogin"] = json!(true);
                }
                if b["autoReconnect"] != old["autoReconnect"] {
                    b["reconnectType"] = json!(if b["autoReconnect"] == true {
                        "simple"
                    } else {
                        "manual"
                    });
                }
            }
            Endpoint::from_session(b).map_err(|e| format!("{} · {e}", strval(&b["name"])))?;
        }
        Ok(())
    }
    pub(super) fn append(&mut self, mut items: Vec<Value>) {
        let books = self.data["books"].as_array_mut().unwrap();
        if !items.is_empty() {
            self.checked.clear();
            self.selected = books.len();
        }
        for b in &mut items {
            b["id"] = json!(profile::unique_id());
        }
        books.extend(items);
    }
    pub(super) fn duplicate(&mut self) {
        if self.checked.is_empty() {
            self.checked.insert(self.selected);
        }
        let copies = std::mem::take(&mut self.checked)
            .into_iter()
            .map(|i| {
                let mut b = self.books()[i].clone();
                b["name"] = json!(format!("{} (2)", strval(&b["name"])));
                b
            })
            .collect();
        self.append(copies);
    }
    pub(super) fn delete(&mut self) {
        let books = self.data["books"].as_array_mut().unwrap();
        if self.checked.is_empty() {
            self.checked.insert(self.selected);
        }
        for i in std::mem::take(&mut self.checked).into_iter().rev() {
            books.remove(i);
        }
        self.selected = self.selected.min(books.len().saturating_sub(1));
    }
    #[cfg(feature = "workflows")]
    pub(super) fn pins(&self) -> BTreeMap<String, String> {
        let mut pins = BTreeMap::new();
        for b in self.books() {
            let v = session(b);
            for h in std::iter::once(v).chain(v["jumpHosts"].as_array().into_iter().flatten()) {
                if let Some(pin) = h["hostFingerprint"].as_str().filter(|p| !p.is_empty()) {
                    pins.insert(scope(h), pin.into());
                }
            }
        }
        pins
    }
    #[cfg(feature = "workflows")]
    pub(super) fn remove_pin(&mut self, key: &str) {
        for b in self.data["books"].as_array_mut().unwrap() {
            let v = if b["sshConfig"].is_object() {
                &mut b["sshConfig"]
            } else {
                b
            };
            let clear = |h: &mut Value| {
                if h["hostFingerprint"].is_string() && (key.is_empty() || key == scope(h)) {
                    h["hostFingerprint"] = json!("")
                }
            };
            clear(v);
            if let Some(hops) = v.get_mut("jumpHosts").and_then(Value::as_array_mut) {
                for h in hops {
                    clear(h)
                }
            }
        }
    }
    pub(super) fn transfer(&mut self, import: bool, cx: &mut Context<Desktop>) {
        self.busy = true;
        let export = if self.checked.is_empty() {
            self.data["books"].clone()
        } else {
            json!(
                self.checked
                    .iter()
                    .map(|&i| &self.books()[i])
                    .collect::<Vec<_>>()
            )
        };
        let select = import.then(|| {
            cx.prompt_for_paths(gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            })
        });
        let dest = (!import)
            .then(|| cx.prompt_for_new_path(std::path::Path::new("."), Some("bookmarks.json")));
        cx.spawn(async move |view, cx| {
            let path = if let Some(select) = select {
                select
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten()
                    .and_then(|mut paths| paths.pop())
            } else {
                dest.unwrap().await.ok().and_then(Result::ok).flatten()
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    let Some(path) = path else { return Ok(vec![]) };
                    if import {
                        let mut v = profile::read(&path)?;
                        if !v.is_array() {
                            v = v.get_mut("connections").ok_or("Expected bookmarks JSON")?.take();
                        }
                        let mut p = Profile::import(json!({}), v)?;
                        for b in &mut p.bookmarks {
                            b.as_object_mut().unwrap().remove("hostFingerprint");
                            if let Some(hops) = b.get_mut("jumpHosts").and_then(Value::as_array_mut)
                            {
                                for h in hops {
                                    if let Some(h) = h.as_object_mut() {
                                        h.remove("hostFingerprint");
                                    }
                                }
                            }
                            b.as_object_mut().unwrap().remove("sshConfig");
                        }
                        Ok(p.bookmarks)
                    } else {
                        let public = Profile::import(json!({}), export)?;
                        let bytes = serde_json::to_vec_pretty(&json!({"format":"auraterm-bookmarks","version":1,"includeSecrets":false,"connections":public.bookmarks}))
                            .map_err(|e| e.to_string())?;
                        std::fs::File::create_new(path)
                            .and_then(|mut f| f.write_all(&bytes))
                            .map_err(|e| e.to_string())?;
                        Ok::<_, String>(vec![])
                    }
                })
                .await;
            let _ = view.update(cx, |d, cx| {
                if let Some(d) = &mut d.ui.preferences {
                    d.busy = false;
                    match result {
                        Ok(items) if !items.is_empty() => {
                            d.append(items);
                            d.reload(cx)
                        }
                        Ok(_) => {}
                        Err(e) => d.message = e,
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
