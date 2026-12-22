//! Shared controls used by Work marketplace views.

use cloak_pack_sdk::view_model::{ViewAction, ViewBlock, ViewBtn, ViewControl, ViewRow, ViewTone};

pub fn ghost_control<C>(
    id: impl Into<String>,
    label: impl Into<String>,
    disabled: bool,
    cmd: C,
) -> ViewControl<C> {
    ViewControl::Action(ViewAction::ghost(id, label, disabled, cmd))
}

pub fn primary_control<C>(
    id: impl Into<String>,
    label: impl Into<String>,
    disabled: bool,
    cmd: C,
) -> ViewControl<C> {
    ViewControl::Action(ViewAction::primary(id, label, disabled, cmd))
}

pub fn danger_control<C>(
    id: impl Into<String>,
    label: impl Into<String>,
    disabled: bool,
    cmd: C,
) -> ViewControl<C> {
    ViewControl::Action(ViewAction::danger(id, label, disabled, cmd))
}

pub fn toggle_control<C>(
    id: impl Into<String>,
    label: impl Into<String>,
    active: bool,
    disabled: bool,
    cmd: C,
) -> ViewControl<C> {
    ViewControl::Action(ViewAction::active(id, label, active, disabled, cmd))
}

pub fn pill<C>(label: impl Into<String>, tone: ViewTone) -> ViewControl<C> {
    ViewControl::Pill {
        label: label.into(),
        tone,
    }
}

pub fn quiet<C>(text: impl Into<String>) -> ViewControl<C> {
    ViewControl::Quiet(text.into())
}

pub fn copy_control<C>(
    id: impl Into<String>,
    label: impl Into<String>,
    value: impl Into<String>,
    disabled: bool,
) -> ViewControl<C> {
    ViewControl::Copy {
        id: id.into(),
        label: label.into(),
        value: value.into(),
        disabled,
    }
}

pub fn checkbox<C>(
    id: impl Into<String>,
    label: impl Into<String>,
    checked: bool,
    disabled: bool,
    cmd: C,
) -> ViewControl<C> {
    ViewControl::Checkbox {
        id: id.into(),
        label: label.into(),
        checked,
        disabled,
        cmd,
    }
}

pub fn choice_strip<T: Copy + PartialEq, C>(
    items: &[(T, &str)],
    active: T,
    map_cmd: impl Fn(T) -> C,
) -> Vec<(String, bool, C)> {
    items
        .iter()
        .map(|&(v, lbl)| (lbl.to_owned(), v == active, map_cmd(v)))
        .collect()
}

pub fn choice_controls<T: Copy + PartialEq, C>(
    prefix: &str,
    items: &[(T, &str)],
    active: T,
    disabled: bool,
    map_cmd: impl Fn(T) -> C,
) -> Vec<ViewControl<C>> {
    items
        .iter()
        .enumerate()
        .map(|(ix, &(v, lbl))| {
            toggle_control(
                format!("{prefix}-{ix}"),
                lbl,
                v == active,
                disabled,
                map_cmd(v),
            )
        })
        .collect()
}

pub fn confirm_row<C>(
    id: impl Into<String>,
    tone: ViewTone,
    title: impl Into<String>,
    body: Option<String>,
    cancel: (impl Into<String>, impl Into<String>, C),
    confirm: (impl Into<String>, impl Into<String>, ViewBtn, bool, C),
) -> ViewRow<C> {
    ViewRow::Confirm {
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

pub fn confirm_block<C>(
    id: impl Into<String>,
    tone: ViewTone,
    title: impl Into<String>,
    body: Option<String>,
    cancel: (impl Into<String>, impl Into<String>, C),
    confirm: (impl Into<String>, impl Into<String>, ViewBtn, bool, C),
) -> ViewBlock<C> {
    ViewBlock::Confirm {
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
