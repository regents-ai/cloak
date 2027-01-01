//! Headless declarative view-model primitives shared across Cloak packs.
//!
//! Packs build pure Rust `Vec<ViewBlock<Cmd>>` projections (zero GPUI dependency);
//! `cloak-desktop` renders any pack view-model through a single `cloak-ui-kit` interpreter.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewTone {
    LiveGreen,
    InfoBlue,
    SecurityOrange,
    ErrorRed,
    Neutral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewBtn {
    Primary,
    Ghost,
    Danger,
    Segment(bool),
}

#[derive(Debug, Clone)]
pub struct ViewAction<C> {
    pub id: String,
    pub label: String,
    pub style: ViewBtn,
    pub disabled: bool,
    pub tooltip: Option<String>,
    pub disabled_reason: Option<String>,
    pub cmd: C,
}

impl<C> ViewAction<C> {
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        style: ViewBtn,
        disabled: bool,
        cmd: C,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            style,
            disabled,
            tooltip: None,
            disabled_reason: None,
            cmd,
        }
    }

    pub fn primary(
        id: impl Into<String>,
        label: impl Into<String>,
        disabled: bool,
        cmd: C,
    ) -> Self {
        Self::new(id, label, ViewBtn::Primary, disabled, cmd)
    }

    pub fn ghost(id: impl Into<String>, label: impl Into<String>, disabled: bool, cmd: C) -> Self {
        Self::new(id, label, ViewBtn::Ghost, disabled, cmd)
    }

    pub fn danger(id: impl Into<String>, label: impl Into<String>, disabled: bool, cmd: C) -> Self {
        Self::new(id, label, ViewBtn::Danger, disabled, cmd)
    }

    pub fn active(
        id: impl Into<String>,
        label: impl Into<String>,
        active: bool,
        disabled: bool,
        cmd: C,
    ) -> Self {
        Self::new(id, label, ViewBtn::Segment(active), disabled, cmd)
    }

    pub fn with_tooltip(mut self, tip: impl Into<String>) -> Self {
        self.tooltip = Some(tip.into());
        self
    }

    pub fn with_disabled_reason(mut self, reason: impl Into<String>) -> Self {
        self.disabled_reason = Some(reason.into());
        self
    }

    pub fn maybe_disabled_reason(mut self, reason: Option<impl Into<String>>) -> Self {
        self.disabled_reason = reason.map(Into::into);
        self
    }
}

#[derive(Debug, Clone)]
pub enum ViewControl<C> {
    Action(ViewAction<C>),
    Pill {
        label: String,
        tone: ViewTone,
    },
    Quiet(String),
    Copy {
        id: String,
        label: String,
        value: String,
        disabled: bool,
    },
    Checkbox {
        id: String,
        label: String,
        checked: bool,
        disabled: bool,
        cmd: C,
    },
}

#[derive(Debug, Clone)]
pub struct ViewMetric {
    pub label: String,
    pub value: String,
    pub subtitle: String,
    pub help: Option<String>,
}

impl ViewMetric {
    pub fn new(
        label: impl Into<String>,
        value: impl Into<String>,
        subtitle: impl Into<String>,
    ) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            subtitle: subtitle.into(),
            help: None,
        }
    }

    pub fn with_help(mut self, tip: impl Into<String>) -> Self {
        self.help = Some(tip.into());
        self
    }
}

#[derive(Debug, Clone)]
pub struct ViewBanner<C> {
    pub id: Option<String>,
    pub tone: ViewTone,
    pub title: String,
    pub body: Option<String>,
    pub actions: Vec<ViewAction<C>>,
}

#[derive(Debug, Clone)]
pub struct ViewConfirm<C> {
    pub id: String,
    pub tone: ViewTone,
    pub title: String,
    pub body: Option<String>,
    pub cancel_id: String,
    pub cancel_label: String,
    pub cancel_cmd: C,
    pub confirm_id: String,
    pub confirm_label: String,
    pub confirm_style: ViewBtn,
    pub confirm_disabled: bool,
    pub confirm_cmd: C,
}

impl<C> ViewConfirm<C> {
    pub fn new(
        id: impl Into<String>,
        tone: ViewTone,
        title: impl Into<String>,
        body: Option<String>,
        cancel: (impl Into<String>, impl Into<String>, C),
        confirm: (impl Into<String>, impl Into<String>, ViewBtn, bool, C),
    ) -> Self {
        Self {
            id: id.into(),
            tone,
            title: title.into(),
            body,
            cancel_id: cancel.0.into(),
            cancel_label: cancel.1.into(),
            cancel_cmd: cancel.2,
            confirm_id: confirm.0.into(),
            confirm_label: confirm.1.into(),
            confirm_style: confirm.2,
            confirm_disabled: confirm.3,
            confirm_cmd: confirm.4,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ViewRow<C> {
    Kv {
        title: String,
        detail: String,
        value: String,
        help: Option<String>,
    },
    Controls {
        title: String,
        detail: String,
        controls: Vec<ViewControl<C>>,
        help: Option<String>,
    },
    Switch {
        id: String,
        title: String,
        detail: String,
        checked: bool,
        disabled: bool,
        disabled_reason: Option<String>,
        help: Option<String>,
        on_toggle: C,
    },
    Meter {
        id: String,
        label: String,
        percent: u64,
        detail: String,
        tone: ViewTone,
    },
    Banner(ViewBanner<C>),
    Mono {
        id: String,
        text: String,
    },
    Steps {
        id: String,
        steps: Vec<(String, u8)>,
    },
    Confirm(Box<ViewConfirm<C>>),
    Slot(u8),
}

impl<C> ViewRow<C> {
    pub fn kv(
        title: impl Into<String>,
        detail: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self::Kv {
            title: title.into(),
            detail: detail.into(),
            value: value.into(),
            help: None,
        }
    }

    pub fn controls(
        title: impl Into<String>,
        detail: impl Into<String>,
        controls: Vec<ViewControl<C>>,
    ) -> Self {
        Self::Controls {
            title: title.into(),
            detail: detail.into(),
            controls,
            help: None,
        }
    }

    pub fn actions(
        title: impl Into<String>,
        detail: impl Into<String>,
        actions: Vec<ViewAction<C>>,
    ) -> Self {
        Self::Controls {
            title: title.into(),
            detail: detail.into(),
            controls: actions.into_iter().map(ViewControl::Action).collect(),
            help: None,
        }
    }

    pub fn action(
        title: impl Into<String>,
        detail: impl Into<String>,
        action: ViewAction<C>,
    ) -> Self {
        Self::actions(title, detail, vec![action])
    }

    pub fn switch(
        id: impl Into<String>,
        title: impl Into<String>,
        detail: impl Into<String>,
        checked: bool,
        disabled: bool,
        on_toggle: C,
    ) -> Self {
        Self::Switch {
            id: id.into(),
            title: title.into(),
            detail: detail.into(),
            checked,
            disabled,
            disabled_reason: None,
            help: None,
            on_toggle,
        }
    }

    pub fn meter(
        id: impl Into<String>,
        label: impl Into<String>,
        percent: u64,
        detail: impl Into<String>,
        tone: ViewTone,
    ) -> Self {
        Self::Meter {
            id: id.into(),
            label: label.into(),
            percent,
            detail: detail.into(),
            tone,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ViewBlock<C> {
    Banner(ViewBanner<C>),
    Section {
        id: String,
        title: Option<String>,
        subtitle: Option<String>,
        rows: Vec<ViewRow<C>>,
    },
    Disclosure {
        id: String,
        title: String,
        detail: Option<String>,
        open: bool,
        toggle_cmd: C,
        rows: Vec<ViewRow<C>>,
    },
    Metrics {
        id: Option<String>,
        title: Option<String>,
        subtitle: Option<String>,
        items: Vec<ViewMetric>,
    },
    HeaderBar {
        title: String,
        subtitle: Option<String>,
        controls: Vec<ViewControl<C>>,
    },
    ChoiceStrip {
        id: String,
        choices: Vec<(String, bool, C)>,
    },
    Confirm(Box<ViewConfirm<C>>),
    Empty {
        id: String,
        title: String,
        body: String,
    },
    Quiet(String),
    Slot(u8),
}

/// Concise fluent builder for rows inside a `ViewBlock::Section`.
#[derive(Debug)]
pub struct ViewRows<C>(pub Vec<ViewRow<C>>);

impl<C> Default for ViewRows<C> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<C> ViewRows<C> {
    pub fn kv(
        &mut self,
        title: impl Into<String>,
        detail: impl Into<String>,
        value: impl Into<String>,
    ) -> &mut Self {
        self.0.push(ViewRow::kv(title, detail, value));
        self
    }

    pub fn act(
        &mut self,
        title: impl Into<String>,
        detail: impl Into<String>,
        action: ViewAction<C>,
    ) -> &mut Self {
        self.0.push(ViewRow::action(title, detail, action));
        self
    }

    pub fn acts(
        &mut self,
        title: impl Into<String>,
        detail: impl Into<String>,
        actions: Vec<ViewAction<C>>,
    ) -> &mut Self {
        self.0.push(ViewRow::actions(title, detail, actions));
        self
    }

    pub fn ctrls(
        &mut self,
        title: impl Into<String>,
        detail: impl Into<String>,
        controls: Vec<ViewControl<C>>,
    ) -> &mut Self {
        self.0.push(ViewRow::controls(title, detail, controls));
        self
    }

    pub fn sw(
        &mut self,
        id: impl Into<String>,
        title: impl Into<String>,
        detail: impl Into<String>,
        checked: bool,
        disabled: bool,
        on_toggle: C,
    ) -> &mut Self {
        self.0.push(ViewRow::switch(
            id, title, detail, checked, disabled, on_toggle,
        ));
        self
    }

    pub fn meter(
        &mut self,
        id: impl Into<String>,
        label: impl Into<String>,
        percent: u64,
        detail: impl Into<String>,
        tone: ViewTone,
    ) -> &mut Self {
        self.0
            .push(ViewRow::meter(id, label, percent, detail, tone));
        self
    }

    pub fn banner(
        &mut self,
        id: Option<&str>,
        tone: ViewTone,
        title: impl Into<String>,
        body: Option<String>,
        actions: Vec<ViewAction<C>>,
    ) -> &mut Self {
        self.0.push(ViewRow::Banner(ViewBanner {
            id: id.map(str::to_owned),
            tone,
            title: title.into(),
            body,
            actions,
        }));
        self
    }

    pub fn mono(&mut self, id: impl Into<String>, text: impl Into<String>) -> &mut Self {
        self.0.push(ViewRow::Mono {
            id: id.into(),
            text: text.into(),
        });
        self
    }

    pub fn steps(
        &mut self,
        id: impl Into<String>,
        steps: impl IntoIterator<Item = (impl Into<String>, u8)>,
    ) -> &mut Self {
        self.0.push(ViewRow::Steps {
            id: id.into(),
            steps: steps.into_iter().map(|(l, s)| (l.into(), s)).collect(),
        });
        self
    }

    pub fn slot(&mut self, slot_id: u8) -> &mut Self {
        self.0.push(ViewRow::Slot(slot_id));
        self
    }

    pub fn push(&mut self, row: ViewRow<C>) -> &mut Self {
        self.0.push(row);
        self
    }

    /// Attach a quiet `?` hover tooltip to the most recently added row.
    pub fn with_help(&mut self, tip: impl Into<String>) -> &mut Self {
        let tip = Some(tip.into());
        if let Some(last) = self.0.last_mut() {
            match last {
                ViewRow::Kv { help, .. }
                | ViewRow::Controls { help, .. }
                | ViewRow::Switch { help, .. } => *help = tip,
                _ => {}
            }
        }
        self
    }
}

/// Concise fluent builder for a sequence of `ViewBlock<C>`.
#[derive(Debug)]
pub struct ViewPage<C>(pub Vec<ViewBlock<C>>);

impl<C> Default for ViewPage<C> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<C> ViewPage<C> {
    pub fn banner(
        &mut self,
        id: Option<&str>,
        tone: ViewTone,
        title: impl Into<String>,
        body: Option<String>,
        actions: Vec<ViewAction<C>>,
    ) -> &mut Self {
        self.0
            .push(ViewBlock::banner(id, tone, title, body, actions));
        self
    }

    pub fn sec(
        &mut self,
        id: impl Into<String>,
        title: Option<&str>,
        subtitle: Option<String>,
        f: impl FnOnce(&mut ViewRows<C>),
    ) -> &mut Self {
        let mut r = ViewRows::default();
        f(&mut r);
        self.0.push(ViewBlock::section(id, title, subtitle, r.0));
        self
    }

    pub fn disclosure(
        &mut self,
        id: impl Into<String>,
        title: impl Into<String>,
        detail: Option<String>,
        open: bool,
        toggle_cmd: C,
        f: impl FnOnce(&mut ViewRows<C>),
    ) -> &mut Self {
        let mut r = ViewRows::default();
        if open {
            f(&mut r);
        }
        self.0.push(ViewBlock::Disclosure {
            id: id.into(),
            title: title.into(),
            detail,
            open,
            toggle_cmd,
            rows: r.0,
        });
        self
    }

    pub fn rows(&mut self, id: impl Into<String>, f: impl FnOnce(&mut ViewRows<C>)) -> &mut Self {
        self.sec(id, None, None, f)
    }

    pub fn metrics(
        &mut self,
        id: Option<&str>,
        title: Option<&str>,
        subtitle: Option<String>,
        items: Vec<ViewMetric>,
    ) -> &mut Self {
        self.0.push(ViewBlock::metrics(
            id,
            title.map(str::to_owned),
            subtitle,
            items,
        ));
        self
    }

    pub fn tabs(&mut self, id: impl Into<String>, choices: Vec<(String, bool, C)>) -> &mut Self {
        self.0.push(ViewBlock::ChoiceStrip {
            id: id.into(),
            choices,
        });
        self
    }

    pub fn header(
        &mut self,
        title: impl Into<String>,
        subtitle: Option<String>,
        controls: Vec<ViewControl<C>>,
    ) -> &mut Self {
        self.0.push(ViewBlock::HeaderBar {
            title: title.into(),
            subtitle,
            controls,
        });
        self
    }

    pub fn slot(&mut self, slot_id: u8) -> &mut Self {
        self.0.push(ViewBlock::Slot(slot_id));
        self
    }

    pub fn empty(
        &mut self,
        id: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> &mut Self {
        self.0.push(ViewBlock::Empty {
            id: id.into(),
            title: title.into(),
            body: body.into(),
        });
        self
    }

    pub fn quiet(&mut self, text: impl Into<String>) -> &mut Self {
        self.0.push(ViewBlock::Quiet(text.into()));
        self
    }

    pub fn push(&mut self, block: ViewBlock<C>) -> &mut Self {
        self.0.push(block);
        self
    }

    pub fn into_blocks(self) -> Vec<ViewBlock<C>> {
        self.0
    }
}

impl<C> ViewBlock<C> {
    pub fn banner(
        id: Option<&str>,
        tone: ViewTone,
        title: impl Into<String>,
        body: Option<String>,
        actions: Vec<ViewAction<C>>,
    ) -> Self {
        Self::Banner(ViewBanner {
            id: id.map(str::to_owned),
            tone,
            title: title.into(),
            body,
            actions,
        })
    }

    pub fn section(
        id: impl Into<String>,
        title: Option<&str>,
        subtitle: Option<String>,
        rows: Vec<ViewRow<C>>,
    ) -> Self {
        Self::Section {
            id: id.into(),
            title: title.map(str::to_owned),
            subtitle,
            rows,
        }
    }

    pub fn rows(id: impl Into<String>, rows: Vec<ViewRow<C>>) -> Self {
        Self::Section {
            id: id.into(),
            title: None,
            subtitle: None,
            rows,
        }
    }

    pub fn metrics(
        id: Option<&str>,
        title: Option<String>,
        subtitle: Option<String>,
        items: Vec<ViewMetric>,
    ) -> Self {
        Self::Metrics {
            id: id.map(str::to_owned),
            title,
            subtitle,
            items,
        }
    }
}
