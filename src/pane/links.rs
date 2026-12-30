use super::*;

impl Metrics {
    // Unlike text selection, links must not clamp clicks in the margins to
    // the first or last cell of the row.
    pub(super) fn link_cell(
        self,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
    ) -> Option<Position> {
        if !bounds.contains(&position) {
            return None;
        }
        Some((
            ((position.x - bounds.left()) / px(self.width())) as usize,
            ((position.y - bounds.top()) / px(self.height())) as usize,
        ))
    }
}

impl Pane {
    pub(crate) fn link_at(&self, position: Point<Pixels>) -> Option<String> {
        let pos = self.display_metrics.link_cell(self.bounds, position)?;
        self.session
            .screen
            .lock_recover()
            .model
            .web_link(pos)
            .map(|link| link.url)
    }

    pub(super) fn clear_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_delay = None;
        if std::mem::take(&mut self.preview_ready) {
            cx.notify();
        }
    }

    pub(crate) fn open_link(&mut self, url: String, cx: &mut Context<Self>) {
        let launch = cx
            .background_executor()
            .spawn(async move { browser::open(&url) });
        cx.spawn(async move |pane, cx| {
            let failed = launch.await.is_err();
            let _ = pane.update(cx, |pane, cx| {
                pane.link_error = failed.then(|| {
                    cx.spawn(async move |pane, cx| {
                        gpui::Timer::after(std::time::Duration::from_secs(5)).await;
                        let _ = pane.update(cx, |pane, cx| {
                            pane.link_error = None;
                            cx.notify();
                        });
                    })
                });
                cx.notify();
            });
        })
        .detach();
    }
}

impl Painter<'_> {
    pub(super) fn highlight_link(
        self,
        link: &WebLink,
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) {
        for (row, cols) in &link.spans {
            let start = bounds.left() + px(self.width() * cols.start as f32);
            let top = bounds.top() + px(self.height() * *row as f32);
            let width = px(self.width() * cols.len() as f32);
            window.paint_quad(fill(
                Bounds::new(point(start, top), size(width, px(self.height()))),
                gpui::rgba(0x40bda740),
            ));
            window.paint_quad(fill(
                Bounds::new(
                    point(start, top + px(self.height() - 2.)),
                    size(width, px(2.)),
                ),
                rgb(0x45cbb4),
            ));
        }
    }

    pub(super) fn link_preview(
        self,
        link: &WebLink,
        language: crate::i18n::Language,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        // HTTP(S) URLs are ASCII after normalization, including IDNA hosts.
        let hint = language.tr(if cfg!(target_os = "macos") {
            "⌘ Click"
        } else {
            "Ctrl Click"
        });
        let cols = ((bounds.size.width - px(16.)) / px(self.width())).floor() as usize;
        let rows = ((bounds.size.height - px(10.)) / px(self.height()) / 2.).floor() as usize;
        if cols < 4 || rows == 0 {
            return;
        }
        let url = &link.url;
        let lines = url.len().div_ceil(cols).min(rows);
        let width = (url.len().min(cols) + 14).min(cols) as f32 * self.width();
        let height = self.height() * lines as f32 + 8.;
        let y = if window.mouse_position().y > bounds.center().y {
            bounds.top()
        } else {
            bounds.bottom() - px(height)
        };
        let x = bounds.left();
        window.paint_quad(gpui::quad(
            Bounds::new(point(x, y), size(px(width + 16.), px(height))),
            px(5.),
            rgb(0x1b2d33),
            px(1.),
            rgb(0x40605f),
            Default::default(),
        ));
        for (i, chunk) in url.as_bytes().chunks(cols).take(lines).enumerate() {
            let mut text = String::from_utf8_lossy(chunk).into_owned();
            let pos = point(x + px(8.), y + px(4. + self.height() * i as f32));
            if i + 1 == lines && url.len() > lines * cols {
                text.truncate(cols - 1);
                text.push('…');
            } else if i + 1 == lines && text.len() + 14 <= cols {
                self.paint_text(
                    hint.into(),
                    (0x85dccc, None),
                    point(pos.x + px((text.len() + 2) as f32 * self.width()), pos.y),
                    false,
                    window,
                    cx,
                );
            }
            self.paint_text(text, (0xe1f4f0, None), pos, true, window, cx);
        }
    }
}
