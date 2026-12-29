//! Local workspace and instrumentation panels. Commands carry the pane
//! identity that the user saw, never a mutable index or a broadcast list.
use super::*;
use auraterm_native::session::trace::Event;
use auraterm_native::transport::{Control, parse_hex};
use gpui::EntityId;
#[cfg(feature = "workflows")]
use profile::templates;
#[cfg(feature = "workflows")]
mod recovery;
#[cfg(all(unix, feature = "workflows"))]
pub(super) mod smoke;
mod views;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Page {
    Recovery,
    Device,
    Events,
    #[cfg(feature = "workflows")]
    Layouts,
    #[cfg(feature = "workflows")]
    Migration,
}
impl Page {
    fn name(self) -> &'static str {
        match self {
            Self::Recovery => "Recovery checklist",
            Self::Device => "Serial controls & HEX",
            Self::Events => "Pane events",
            #[cfg(feature = "workflows")]
            Self::Layouts => "Named workspaces",
            #[cfg(feature = "workflows")]
            Self::Migration => "Migration summary",
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Owner(EntityId, u64);
impl Owner {
    fn of(p: &Entity<Pane>, cx: &App) -> Self {
        Self(
            p.entity_id(),
            p.read(cx).session.screen.lock_recover().connection_epoch,
        )
    }
}
#[derive(Clone, Copy)]
pub(super) enum Input {
    Hex(Owner),
    Line(Owner),
    Filter,
    #[cfg(feature = "workflows")]
    Name,
}
impl Input {
    pub(super) fn hint(self) -> &'static str {
        match self {
            Self::Hex(_) => "HEX bytes · 00 0D 0A FF · Enter to preview",
            Self::Line(_) => "Baud data stop parity flow · 115200 8 1 none none",
            Self::Filter => "Filter received text across panes",
            #[cfg(feature = "workflows")]
            Self::Name => "Workspace name",
        }
    }
}
#[derive(Clone, Copy)]
pub(super) enum Op {
    Open(Page),
    Close,
    Edit(Input),
    Send(Owner),
    Discard,
    Control(Owner, Control),
    Capture(bool),
    ClearFilter,
    Jump(EntityId, u64),
    Resume,
    Focus(EntityId),
    Reconnect(EntityId),
    #[cfg(feature = "workflows")]
    Load(usize),
    #[cfg(feature = "workflows")]
    Remove(usize, bool),
    #[cfg(feature = "workflows")]
    Review(Owner, usize),
}
#[derive(Default)]
pub(super) struct Studio {
    pub(super) page: Option<Page>,
    refresh: Option<gpui::Task<()>>,
    hex: Option<(Owner, Vec<u8>)>,
    filter: String,
    anchor: Option<(Instant, Vec<(EntityId, Event)>)>,
    #[cfg(feature = "workflows")]
    layouts: Vec<templates::Entry>,
    #[cfg(feature = "workflows")]
    deleting: Option<usize>,
    #[cfg(feature = "workflows")]
    tunnels: Vec<recovery::Forward>,
}

fn params_text(p: auraterm_native::serial_params::SerialParams) -> String {
    format!(
        "{} {} {} {:?} {:?}",
        p.baud_rate, p.data_bits, p.stop_bits, p.parity, p.flow_control
    )
    .to_ascii_lowercase()
}
fn hex(data: &[u8]) -> String {
    data.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}
impl Desktop {
    fn device_pane(&self, owner: Owner, cx: &App) -> Result<&Entity<Pane>, String> {
        let p = self.tabs.focused();
        let pane = p.read(cx);
        if Owner::of(p, cx) != owner
            || pane.device.is_none()
            || !pane.session.screen.lock_recover().status.is_empty()
        {
            return Err("Device changed or offline · Review again".into());
        }
        Ok(p)
    }
    pub(super) fn submit_studio(
        &mut self,
        input: Input,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match input {
            #[cfg(feature = "workflows")]
            Input::Name => {
                let path = self.ui.path.as_deref().ok_or("No profile")?;
                templates::save(path, text, self.tabs.map(|p| p.read(cx).record.clone()))?;
                self.run_studio(Op::Open(Page::Layouts), w, cx)?;
            }
            Input::Filter => {
                self.ui.studio.filter = text.into();
                self.ui.studio.anchor = None;
            }
            Input::Hex(owner) => {
                self.device_pane(owner, cx)?;
                let bytes = parse_hex(text)?;
                if bytes.len() > 1024 {
                    return Err("HEX preview limited to 1024 bytes".into());
                }
                self.ui.studio.hex = Some((owner, bytes));
            }
            Input::Line(owner) => {
                if text.split_whitespace().count() != 5 {
                    return Err(input.hint().into());
                }
                let Endpoint::Serial(_, params) =
                    Endpoint::parse(&format!("serial device {text}"))?
                else {
                    unreachable!()
                };
                self.run_studio(Op::Control(owner, Control::Params(params)), w, cx)?;
            }
        }
        Ok(())
    }
    pub(super) fn close_studio(&mut self, cx: &App) {
        let s = &mut self.ui.studio;
        if s.page.take().is_none() {
            return;
        }
        s.refresh = None;
        s.hex = None;
        s.anchor = None;
        s.filter.clear();
        for p in self.tabs.tabs.iter().flat_map(|t| &t.panes) {
            p.read(cx).session.trace.set(false);
        }
    }
    fn focus_pane(
        &mut self,
        id: EntityId,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (t, i) = self
            .tabs
            .tabs
            .iter()
            .enumerate()
            .find_map(|(t, tab)| {
                tab.panes
                    .iter()
                    .position(|p| p.entity_id() == id)
                    .map(|i| (t, i))
            })
            .ok_or("Pane closed")?;
        self.tabs.active = t;
        self.act(Action::Focus(i), w, cx);
        Ok(())
    }
    pub(super) fn run_studio(
        &mut self,
        op: Op,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match op {
            Op::Open(page) => {
                #[cfg(feature = "workflows")]
                if page == Page::Layouts {
                    self.ui.studio.layouts =
                        templates::list(self.ui.path.as_deref().ok_or("No profile")?)?;
                    self.ui.studio.deleting = None;
                }
                if !matches!(page, Page::Device | Page::Events) {
                    self.close_studio(cx);
                }
                let s = &mut self.ui.studio;
                s.page = Some(page);
                s.hex = None;
                if matches!(page, Page::Device | Page::Events | Page::Recovery)
                    && s.refresh.is_none()
                {
                    s.refresh = Some(cx.spawn(async move |view, cx| {
                        loop {
                            Timer::after(Duration::from_millis(400)).await;
                            if view.update(cx, |_, cx| cx.notify()).is_err() {
                                break;
                            }
                        }
                    }));
                }
            }
            Op::Close => self.close_studio(cx),
            Op::Edit(input) => {
                let value = match input {
                    Input::Line(o) => params_text(
                        self.device_pane(o, cx)?
                            .read(cx)
                            .device
                            .as_ref()
                            .and_then(|d| d.status())
                            .ok_or("Device not ready")?
                            .requested,
                    ),
                    Input::Filter => self.ui.studio.filter.clone(),
                    Input::Hex(_) => {
                        self.ui.studio.hex = None;
                        String::new()
                    }
                    #[cfg(feature = "workflows")]
                    Input::Name => String::new(),
                };
                self.prompt(Form::Studio(input), value, w, cx)
            }
            Op::Control(owner, op) => {
                let pane = self.device_pane(owner, cx)?.read(cx);
                pane.device.as_ref().unwrap().control(op)?;
                self.ui.message = "Line control queued".into();
            }
            Op::Send(owner) => {
                let (original, bytes) = self.ui.studio.hex.take().ok_or("Preview expired")?;
                if original != owner {
                    return Err("Preview expired".into());
                }
                let session = &self.device_pane(owner, cx)?.read(cx).session;
                let at = Instant::now();
                session.try_send(&bytes)?;
                session.trace.queued_hex(at, &bytes);
                self.ui.message = format!(
                    "HEX · {} B · {}",
                    bytes.len(),
                    self.tabs.focused().read(cx).session.id
                );
            }
            Op::Discard => self.ui.studio.hex = None,
            Op::Focus(id) => self.focus_pane(id, w, cx)?,
            Op::Reconnect(id) => {
                self.focus_pane(id, w, cx)?;
                let pane = self.tabs.focused().read(cx);
                if !pane.session.is_closed() {
                    return Err("Session still running".into());
                }
                self.run_cmd(Cmd::Reconnect, w, cx)?;
            }
            Op::Jump(id, sequence) => {
                let tab = self.tabs.current();
                let source = tab
                    .panes
                    .iter()
                    .find(|p| p.entity_id() == id)
                    .ok_or("Pane closed")?;
                let selected = source
                    .read(cx)
                    .session
                    .trace
                    .locate(sequence)
                    .ok_or("Event expired")?;
                // Freeze the exact line even when a single read contained many
                // lines with identical timestamps. Keep the comparison stable
                // if subsequent output evicts the selected event.
                let context = tab
                    .panes
                    .iter()
                    .filter_map(|p| {
                        let e = if p.entity_id() == id {
                            selected.clone()
                        } else {
                            p.read(cx).session.trace.closest(selected.at)?
                        };
                        Some((p.entity_id(), e))
                    })
                    .collect();
                self.focus_pane(id, w, cx)?;
                self.ui.studio.anchor = Some((selected.at, context));
                if !selected.tx && !self.ui.studio.filter.is_empty() {
                    self.ui.query = self.ui.studio.filter.clone();
                    self.search(false, true, cx)
                }
            }
            Op::Capture(on) => {
                self.ui.studio.anchor = None;
                for p in self.tabs.tabs.iter().flat_map(|t| &t.panes) {
                    let pane = p.read(cx);
                    let selected = if self.ui.studio.page == Some(Page::Device) {
                        p == self.tabs.focused()
                    } else {
                        self.tabs.current().panes.contains(p)
                    };
                    if !on
                        || (selected
                            && !matches!(
                                pane.record["session"]["protocol"].as_str(),
                                Some("assist" | "relay")
                            ))
                    {
                        pane.session.trace.set(on)
                    }
                }
            }
            Op::Resume => self.ui.studio.anchor = None,
            Op::ClearFilter => {
                self.ui.studio.filter.clear();
                self.ui.studio.anchor = None;
            }
            #[cfg(feature = "workflows")]
            Op::Load(index) => {
                let records = self
                    .ui
                    .studio
                    .layouts
                    .get(index)
                    .ok_or("Refresh list")?
                    .open(&self.ui.profile)?;
                if self.tabs.tabs.iter().map(|t| t.panes.len()).sum::<usize>()
                    + records.tabs.iter().map(|t| t.panes.len()).sum::<usize>()
                    > 100
                {
                    return Err("At most 100 sessions".into());
                }
                let opened = self
                    .ui
                    .launch(Some(records), &self.broker, &mut self.next, cx);
                self.tabs.active = self.tabs.tabs.len() + opened.active;
                self.tabs.tabs.extend(opened.tabs);
                self.tabs.focused().read(cx).focus.focus(w);
                self.run_studio(Op::Open(Page::Recovery), w, cx)?;
            }
            #[cfg(feature = "workflows")]
            Op::Remove(index, confirmed) => {
                if confirmed && self.ui.studio.deleting == Some(index) {
                    self.ui
                        .studio
                        .layouts
                        .get(index)
                        .ok_or("Refresh list")?
                        .remove()?;
                    self.run_studio(Op::Open(Page::Layouts), w, cx)?;
                } else {
                    self.ui.studio.deleting = Some(index);
                }
            }
            #[cfg(feature = "workflows")]
            Op::Review(owner, i) => self.review_forward(owner, i, w, cx)?,
        }
        Ok(())
    }
}
