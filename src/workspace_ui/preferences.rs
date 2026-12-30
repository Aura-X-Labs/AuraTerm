//! Modal preferences and bookmark manager. A draft owns all editing fields.
use super::*;
use gpui::{FontWeight, ScrollHandle, Subscription, rgba};
use std::sync::LazyLock;
mod controls;
mod manager;
#[cfg(feature = "workflows")]
mod password;
#[cfg(feature = "workflows")]
use password::Password;
#[cfg(feature = "workflows")]
mod services;
use controls::{Control, Row};

static THEMES: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("preferences/themes.json")).unwrap());
#[derive(Clone, Copy, PartialEq)]
enum Page {
    Terminal,
    Keyboard,
    Theme,
    Automation,
    Ai,
    Security,
    Books,
}
use Page::*;
#[derive(Clone)]
enum Edit {
    Close,
    Save,
    Page(Page),
    Toggle(String),
    Set(String, String),
    Theme(String),
    Select(usize),
    #[cfg(feature = "workflows")]
    ViewPassword,
    #[cfg(feature = "workflows")]
    HidePassword,
    Check(usize),
    CheckVisible,
    MoveGroup,
    Connect(usize),
    Duplicate,
    Delete,
    Current,
    New,
    Import,
    Export,
    AddRule,
    RemoveRule(usize),
    #[cfg(feature = "workflows")]
    ResetPin(String),
    #[cfg(feature = "workflows")]
    ResetAll,
    #[cfg(feature = "workflows")]
    Service(services::Action),
}

pub(super) struct Dialog {
    page: Page,
    data: Value,
    initial: Vec<Value>,
    fields: Vec<(String, Entity<Field>)>,
    observers: Vec<Subscription>,
    focus: gpui::FocusHandle,
    scroll: ScrollHandle,
    list: ScrollHandle,
    selected: usize,
    checked: std::collections::BTreeSet<usize>,
    search: Entity<Field>,
    confirm: bool,
    pub(super) message: String,
    busy: bool,
    #[cfg(feature = "workflows")]
    password: Password,
}

fn field(text: String, secret: bool, cx: &mut App) -> Entity<Field> {
    cx.new(|cx| {
        let mut f = Field::new(text, cx);
        f.secret = secret;
        f.placeholder = Some(String::new());
        f
    })
}
fn color(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}
fn strval(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", "),
        _ => v.to_string(),
    }
}
fn defaults(settings: &Value) -> Value {
    let mut data = json!({"language":"system","fontSize":15,"nativeRenderer":"auto","fontFamily":crate::pane::FONT,"scrollback":10000,
      "shellPath":"","logSavePath":"","logFileNameTemplate":"{session}_{timestamp}","zmodemDownloadPath":"",
      "copyOnSelect":settings["ctrlCCopy"] != false,"ctrlCCopy":true,"ctrlVPaste":true,"optionAsMeta":"none","osc52Copy":false,"middleClickPaste":true,"showInputBar":true,"restoreTabsOnStartup":true,
      "uiThemeMode":"follow-terminal","theme":THEMES["Aura Dark"],"autoOpenSftp":false,
      "outputRules":[],"autoShareToCloud":false,"allowRemoteSend":false,"liveRelay":{},
      "aiConfig":{"enabled":false,"provider":"anthropic","model":"claude-opus-4-8"}});
    for (k, v) in data.as_object_mut().unwrap() {
        if !settings[k].is_null()
            && (!v.is_object() || settings[k].is_object())
            && (!v.is_array() || settings[k].is_array())
        {
            *v = settings[k].clone();
        }
    }
    for (key, v) in THEMES["Aura Dark"].as_object().unwrap() {
        if data["theme"][key].is_null() {
            data["theme"][key] = v.clone();
        }
    }
    data
}
impl Dialog {
    fn text(&self, key: &str, cx: &App) -> String {
        self.fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, f)| f.read(cx).text.clone())
            .unwrap_or_else(|| self.data.pointer(key).map(strval).unwrap_or_default())
    }
    fn flush(&mut self, cx: &App) {
        for (path, f) in &self.fields {
            if f.read(cx).secret {
                continue;
            }
            let Some((base, k)) = path.rsplit_once('/') else {
                continue;
            };
            if let Some(obj) = self.data.pointer_mut(base) {
                let value = &f.read(cx).text;
                if strval(&obj[k]) == *value {
                    continue;
                }
                obj[k] = if k == "hosts" {
                    json!(
                        value
                            .split(',')
                            .map(str::trim)
                            .filter(|v| !v.is_empty())
                            .collect::<Vec<_>>()
                    )
                } else if matches!(
                    k,
                    "port"
                        | "fontSize"
                        | "scrollback"
                        | "cooldownMs"
                        | "idleTimeoutMinutes"
                        | "maxTokens"
                        | "baudRate"
                ) {
                    if value.trim().is_empty() && k == "maxTokens" {
                        Value::Null
                    } else {
                        value
                            .trim()
                            .parse::<u64>()
                            .map_or_else(|_| json!(value), |n| json!(n))
                    }
                } else {
                    json!(value)
                };
            }
        }
    }
    fn reload(&mut self, cx: &mut Context<Desktop>) {
        self.fields.clear();
        self.observers.clear();
        self.scroll.scroll_to_item(0);
        let observe = |d: &mut Desktop, _, cx: &mut Context<Desktop>| {
            if let Some(dialog) = &d.ui.preferences {
                dialog.list.scroll_to_item(0);
            }
            #[cfg(feature = "workflows")]
            d.hide_password(cx);
            cx.notify()
        };
        if self.page == Books {
            self.observers.push(cx.observe(&self.search, observe));
        }
        for row in self.rows() {
            if let Control::Input(key, secret) = row.control {
                let f = field(
                    if secret {
                        String::new()
                    } else {
                        self.text(&key, cx)
                    },
                    secret,
                    cx,
                );
                #[cfg(feature = "workflows")]
                if self.page == Books {
                    self.observers
                        .push(cx.observe(&f, |d, _, cx| d.hide_password(cx)));
                }
                if self.page == Theme {
                    self.observers.push(cx.observe(&f, |_, _, cx| cx.notify()));
                }
                self.fields.push((key, f));
            }
        }
    }
    fn validate(&mut self) -> Result<(), String> {
        if self.page == Books {
            return self.validate_books();
        }
        for (k, min, max) in [("fontSize", 8, 72), ("scrollback", 0, 100000)] {
            if !self.data[k]
                .as_u64()
                .is_some_and(|n| (min..=max).contains(&n))
            {
                return Err(format!("{k} · {min} – {max}"));
            }
        }
        for k in THEMES["Aura Dark"].as_object().unwrap().keys() {
            if self.data["theme"][k].as_str().and_then(color).is_none() {
                return Err(format!("{k} · #RRGGBB"));
            }
        }
        #[cfg(feature = "workflows")]
        self.validate_services()?;
        Ok(())
    }
}

impl Desktop {
    #[cfg(feature = "workflows")]
    pub(super) fn open_ai_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_preferences(false, w, cx);
        if self.ui.preferences.is_some() {
            self.edit_preferences(Edit::Page(Ai), w, cx);
        }
    }

    pub(super) fn open_preferences(&mut self, books: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.ui.picker.is_some() || self.ui.input.dialog.is_some() || self.ui.ssh_dialog_open() {
            return;
        }
        self.reset_input(w, cx);
        let mut data = defaults(&self.ui.profile.settings);
        data["books"] = json!(self.ui.profile.bookmarks);
        let focus = cx.focus_handle();
        focus.focus(w);
        let mut d = Dialog {
            page: if books { Books } else { Terminal },
            data,
            initial: self.ui.profile.bookmarks.clone(),
            fields: vec![],
            observers: vec![],
            focus,
            scroll: ScrollHandle::new(),
            list: ScrollHandle::new(),
            selected: 0,
            checked: Default::default(),
            search: field(String::new(), false, cx),
            confirm: false,
            message: String::new(),
            busy: false,
            #[cfg(feature = "workflows")]
            password: Password::Hidden,
        };
        #[cfg(feature = "workflows")]
        if !books {
            d.load_services(&self.ui);
        }
        d.reload(cx);
        if books {
            let lang = Language::from_settings(&self.ui.profile.settings);
            d.search.update(cx, |f, _| {
                f.placeholder = Some(lang.tr("Search by name, host or group").into());
                f.focus.focus(w);
            });
        }
        self.ui.preferences = Some(d);
        cx.notify();
    }

    pub(super) fn preferences_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(d) = self.ui.preferences.as_ref() else {
            return false;
        };
        let k = &e.keystroke;
        let action = match k.key.as_str() {
            #[cfg(feature = "workflows")]
            "escape" if !matches!(d.password, Password::Hidden) => Edit::HidePassword,
            #[cfg(feature = "workflows")]
            "enter" if matches!(&d.password, Password::Master(_, f) if f.read(cx).focus.is_focused(w)) => {
                Edit::ViewPassword
            }
            "escape" => Edit::Close,
            "s" | "enter" if k.modifiers.platform || k.modifiers.control => Edit::Save,
            "enter" if d.page == Books && d.search.read(cx).focus.is_focused(w) => {
                let Some(index) = d.matches(cx).first().copied() else {
                    return true;
                };
                Edit::Select(index)
            }
            "tab" => {
                let mut fields: Vec<_> = d.fields.iter().map(|(_, f)| f).collect();
                if d.page == Books {
                    fields.insert(0, &d.search);
                }
                let n = fields.len();
                if n > 0 {
                    let i = fields
                        .iter()
                        .position(|f| f.read(cx).focus.is_focused(w))
                        .map_or(0, |i| {
                            if k.modifiers.shift {
                                (i + n - 1) % n
                            } else {
                                (i + 1) % n
                            }
                        });
                    fields[i].read(cx).focus.focus(w);
                    if let Some((key, _)) = d.fields.iter().find(|(_, f)| f == fields[i])
                        && let Some(row) = d.rows().iter().position(
                            |r| matches!(&r.control, Control::Input(path, _) if key == path),
                        )
                    {
                        d.scroll.scroll_to_item(row);
                    }
                    cx.notify();
                }
                return true;
            }
            _ => return d.focus.is_focused(w) || k.modifiers.control || k.key == "enter",
        };
        if !e.is_held {
            self.edit_preferences(action, w, cx)
        }
        true
    }

    fn edit_preferences(&mut self, action: Edit, w: &mut Window, cx: &mut Context<Self>) {
        let Some(mut d) = self.ui.preferences.take() else {
            return;
        };
        cx.notify();
        if d.busy {
            self.ui.preferences = Some(d);
            return;
        }
        d.flush(cx);
        d.message.clear();
        #[cfg(feature = "workflows")]
        if !matches!(action, Edit::ViewPassword) {
            d.password = Password::Hidden;
        }
        let confirm = d.confirm;
        d.confirm = false;
        let mut rebuild = true;
        match action {
            Edit::Close => {
                self.tabs.focused().read(cx).focus.focus(w);
                return;
            }
            Edit::Save | Edit::New | Edit::Connect(_) => {
                match self.commit_preferences(&mut d, cx) {
                    Ok(()) => {
                        self.tabs.focused().read(cx).focus.focus(w);
                        match action {
                            Edit::Connect(i) => self.command(Cmd::Open(i), w, cx),
                            Edit::New => self.command(Cmd::NewSession, w, cx),
                            _ => {}
                        }
                        return;
                    }
                    Err(e) => d.message = e,
                }
                rebuild = false;
            }
            #[cfg(feature = "workflows")]
            Edit::ViewPassword => {
                if let Err(message) = d.view_password(&self.ui, w, cx) {
                    d.password = Password::Hidden;
                    d.message = message.into();
                }
                rebuild = false;
            }
            #[cfg(feature = "workflows")]
            Edit::HidePassword => {
                d.focus.focus(w);
                rebuild = false;
            }
            Edit::Page(p) => d.page = p,
            Edit::Toggle(path) => {
                if let Some((base, k)) = path.rsplit_once('/')
                    && let Some(v) = d.data.pointer_mut(base)
                {
                    v[k] = json!(v[k] != true);
                }
                rebuild = false;
            }
            Edit::Set(path, value) => {
                if let Some((base, k)) = path.rsplit_once('/')
                    && let Some(v) = d.data.pointer_mut(base)
                {
                    v[k] = json!(value);
                }
                if path == "/shellPath"
                    && let Some((_, field)) = d.fields.iter().find(|(k, _)| *k == path)
                {
                    field.update(cx, |f, cx| f.replace(strval(&d.data["shellPath"]), cx));
                }
                rebuild = false;
            }
            Edit::Theme(name) => d.data["theme"] = THEMES[&name].clone(),
            Edit::AddRule => {
                if let Some(a) = d.data["outputRules"].as_array_mut() {
                    a.push(json!({"id":profile::unique_id(),"name":"","pattern":"","scope":"global","enabled":true,"isRegex":false,"cooldownMs":2000,"foreground":"#ff6b6b"}));
                }
            }
            Edit::RemoveRule(i) => {
                if let Some(rules) = d.data["outputRules"].as_array_mut()
                    && i < rules.len()
                {
                    rules.remove(i);
                }
            }
            #[cfg(feature = "workflows")]
            Edit::ResetPin(scope) => {
                d.remove_pin(&scope);
            }
            #[cfg(feature = "workflows")]
            Edit::ResetAll => {
                if confirm {
                    d.remove_pin("")
                } else {
                    d.confirm = true;
                    rebuild = false;
                }
            }
            Edit::Current => {
                let mut p = Profile::default();
                match Endpoint::from_session(&self.tabs.focused().read(cx).record["session"])
                    .and_then(|ep| p.bookmark(&ep.title(), &ep))
                {
                    Ok(()) => d.append(p.bookmarks),
                    Err(e) => d.message = e,
                }
            }
            Edit::Check(i) => {
                if !d.checked.insert(i) {
                    d.checked.remove(&i);
                }
            }
            Edit::CheckVisible => {
                if d.checked.is_empty() {
                    d.checked.extend(d.matches(cx));
                } else {
                    d.checked.clear();
                }
            }
            Edit::MoveGroup => {
                for &i in &d.checked {
                    d.data["books"][i]["group"] =
                        json!(d.data["moveGroup"].as_str().unwrap_or_default().trim());
                }
                d.checked.clear();
            }
            Edit::Select(i) => {
                d.checked.clear();
                d.selected = i;
            }
            Edit::Duplicate => d.duplicate(),
            Edit::Delete => {
                if confirm {
                    d.delete()
                } else {
                    d.confirm = true;
                    rebuild = false;
                }
            }
            Edit::Import | Edit::Export => {
                d.transfer(matches!(action, Edit::Import), cx);
                rebuild = false;
            }
            #[cfg(feature = "workflows")]
            Edit::Service(a) => {
                if matches!(a, services::Action::AutoUnlock) {
                    self.ui.preferences = Some(d);
                    self.command(Cmd::AutoUnlock, w, cx);
                    return;
                }
                if let Err(e) = d.service(a, &self.ui, cx) {
                    d.message = e;
                }
                rebuild = false;
            }
        }
        if rebuild {
            d.focus.focus(w);
            d.reload(cx);
        }
        self.ui.preferences = Some(d);
    }

    fn commit_preferences(&mut self, d: &mut Dialog, cx: &mut Context<Self>) -> Result<(), String> {
        if self.ui.imported {
            return Err("Save and reopen the imported workspace first".into());
        }
        d.validate()?;
        let mut next = self.ui.profile.clone();
        if d.initial != next.bookmarks {
            return Err("Bookmarks changed · Reopen the dialog".into());
        }
        next.bookmarks =
            serde_json::from_value(d.data["books"].clone()).map_err(|e| e.to_string())?;
        if d.page != Books {
            for k in defaults(&next.settings).as_object().unwrap().keys() {
                if !matches!(
                    k.as_str(),
                    "outputRules"
                        | "aiConfig"
                        | "autoShareToCloud"
                        | "allowRemoteSend"
                        | "liveRelay"
                ) {
                    next.settings[k] = d.data[k].clone();
                }
            }
        }
        let persist = || -> Result<(), String> {
            if let Some(path) = &self.ui.path {
                next.save_preferences(path, d.page != Books, next.bookmarks != d.initial)?;
            }
            Ok(())
        };
        #[cfg(feature = "workflows")]
        if d.page != Books {
            d.save_services(persist)?;
        } else {
            persist()?;
        }
        #[cfg(not(feature = "workflows"))]
        persist()?;
        self.ui.install_profile(next);
        if d.page != Books {
            for t in &self.tabs.tabs {
                for p in &t.panes {
                    self.ui.configure(p, cx)
                }
            }
        }
        Ok(())
    }
}

const PAGES: [(Page, &str); 6] = [
    (Terminal, "Terminal"),
    (Keyboard, "Keyboard"),
    (Theme, "Theme"),
    (Automation, "Automation"),
    (Ai, "AI"),
    (Security, "Security"),
];

#[cfg(feature = "workflows")]
impl Desktop {
    pub(super) fn dialog_smoke(
        &mut self,
        step: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if step == 27 || step == 39 {
            self.command(Cmd::Settings, w, cx);
            return true;
        }
        if self.tabs.focused().read(cx).focused_at_draw {
            return false;
        }
        let Some(d) = self.ui.preferences.as_ref() else {
            return false;
        };
        let action = match step {
            28 => Edit::Page(Keyboard),
            29 => Edit::Page(Theme),
            30 => Edit::Theme("Shanghai Dawn".into()),
            31 => Edit::Page(Automation),
            32 => Edit::AddRule,
            33 => Edit::Page(Ai),
            34 => Edit::Page(Security),
            35 => {
                if d.fields.iter().any(|(_, f)| !f.read(cx).secret) {
                    return false;
                }
                self.edit_preferences(Edit::Close, w, cx);
                if self.ui.profile.settings["theme"] == THEMES["Shanghai Dawn"] {
                    return false;
                }
                self.command(Cmd::ManageBookmarks, w, cx);
                let dialog = self.ui.preferences.as_mut().unwrap();
                let books = dialog.data["books"].as_array_mut().unwrap();
                for i in 0..30 {
                    books.push(json!({"name": format!("Test bookmark {i}"), "host":"example.test", "group":"测试", "protocol":"ssh"}));
                }
                return true;
            }
            36 => {
                let Some(row) = d.list.bounds_for_item(0) else {
                    return false;
                };
                let visible = (d.list.bounds().size.height / row.size.height).floor();
                if row.size.height != px(30.) || visible < 14. {
                    return false;
                }
                println!(
                    "AURATERM_BOOKMARK_LIST row={} visible={visible}",
                    f32::from(row.size.height)
                );
                let dialog = self.ui.preferences.as_mut().unwrap();
                dialog.data["books"] = json!(dialog.initial);
                Edit::Duplicate
            }
            37 => {
                if d.books().len() != 2 || d.books()[0]["id"] == d.books()[1]["id"] {
                    return false;
                }
                Edit::Delete
            }
            40 => Edit::Page(Theme),
            41 => Edit::Theme("Nord Frost".into()),
            42 => {
                self.edit_preferences(Edit::Save, w, cx);
                if self.ui.preferences.is_some()
                    || self.ui.profile.settings["theme"] != THEMES["Nord Frost"]
                {
                    return false;
                }
                println!("AURATERM_PREFERENCES_SMOKE pages=6 save=ok cancel=ok bookmark_edit=ok");
                return true;
            }
            _ => {
                if !d.confirm {
                    return false;
                }
                self.edit_preferences(Edit::Delete, w, cx);
                self.edit_preferences(Edit::Save, w, cx);
                return self.ui.preferences.is_none() && self.ui.profile.bookmarks.len() == 1;
            }
        };
        self.edit_preferences(action, w, cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_settings_default_to_legacy_behavior_and_round_trip_independently() {
        let legacy = defaults(&json!({"ctrlCCopy":false}));
        assert_eq!(legacy["copyOnSelect"], false);
        assert_eq!(legacy["osc52Copy"], false);
        assert_eq!(legacy["optionAsMeta"], "none");
        let independent = defaults(
            &json!({"copyOnSelect":false,"ctrlCCopy":true,"optionAsMeta":"left","osc52Copy":true}),
        );
        assert_eq!(independent["copyOnSelect"], false);
        assert_eq!(independent["ctrlCCopy"], true);
        #[cfg(feature = "workflows")]
        {
            let temp = tempfile::tempdir().unwrap();
            let file = temp.path().join("profile.json");
            let p = Profile::import(independent, json!([])).unwrap();
            p.save_preferences(&file, true, false).unwrap();
            let saved = Profile::load(&file).unwrap();
            assert_eq!(saved.settings["copyOnSelect"], false);
            assert_eq!(saved.settings["ctrlCCopy"], true);
            assert_eq!(saved.settings["osc52Copy"], true);
            assert_eq!(saved.settings["optionAsMeta"], "left");
        }
    }
    #[test]
    fn legacy_presets_have_all_twenty_colors() {
        let themes = THEMES.as_object().unwrap();
        assert_eq!(themes.len(), 8);
        for theme in themes.values() {
            assert_eq!(theme.as_object().unwrap().len(), 20);
            for key in THEMES["Aura Dark"].as_object().unwrap().keys() {
                assert!(color(theme[key].as_str().unwrap()).is_some());
            }
        }
    }
}
