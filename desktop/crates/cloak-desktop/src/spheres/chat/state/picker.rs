use super::*;

impl ChatCtx {
    fn start_picker_load(&self, cx: &mut App) -> Task<()> {
        self.service.workspace_refresh_local_models_async();
        let service = self.service.clone();
        let ui = self.ui.downgrade();
        cx.spawn(async move |cx| {
            let pearl = cx
                .background_executor()
                .spawn(async move { service.pearl_picker_catalog() })
                .await;
            let _ = ui.update(cx, |u, cx| {
                if u.s.picker_open {
                    u.s.picker_pearl = pearl;
                    u.s.picker_load = None;
                    cx.notify();
                }
            });
        })
    }

    pub fn toggle_picker(&self, group: &'static str, w: &mut Window, cx: &mut App) {
        if self.ui.read(cx).s.picker_open {
            self.close_picker(w, cx);
            return;
        }
        let wid = self.parent.read(cx).window_id.clone();
        clear_saved_picker_state(&wid, cx);
        self.open_picker(group, None, w, cx);
    }

    pub fn open_picker(
        &self,
        group: &'static str,
        saved: Option<SavedPickerState>,
        w: &mut Window,
        cx: &mut App,
    ) {
        let load = self.start_picker_load(cx);
        self.ui.update(cx, |u, cx| {
            u.s.picker_return_focus = w.focused(cx);
            u.picker_group = group;
            let mut query = String::new();
            if let Some(saved) = saved {
                query = saved.query;
                u.s.picker_compare_open = saved.compare_open;
                u.s.picker_compare = saved.compare;
            }
            u.picker_search_input
                .update(cx, |s, cx| s.set_value(query, w, cx));
            w.focus(&u.picker_search_input.focus_handle(cx), cx);
            u.s.reset_picker_catalog();
            u.s.picker_load = Some(load);
            u.s.picker_open = true;
            u.s.show_model_catalog = false;
            u.s.compact_controls_open = false;
            cx.notify();
        });
    }

    pub fn navigate_from_picker(&self, target: CloakDestination, w: &mut Window, cx: &mut App) {
        let (wid, svc_gen) = {
            let par = self.parent.read(cx);
            (
                par.window_id.clone(),
                par.session.read(cx).service_generation,
            )
        };
        let saved = {
            let u = self.ui.read(cx);
            u.s.picker_open.then(|| SavedPickerState {
                thread_id: u.active_draft_thread_id.clone(),
                group: u.picker_group,
                query: u.picker_search_input.read(cx).value().to_string(),
                compare_open: u.s.picker_compare_open,
                compare: u.s.picker_compare.clone(),
                svc_gen,
            })
        };
        let left_chat = self.parent.update(cx, |ws, cx| {
            ws.navigate_with_return(
                "Chat",
                CloakDestination::Chat { item_id: None },
                target,
                w,
                cx,
            );
            ws.active_sphere != crate::state::CloakSphere::Chat
        });
        if left_chat && let Some(state) = saved {
            save_picker_state(&wid, state, w, cx);
        }
    }

    #[cfg(feature = "pack-work-markets")]
    pub fn refresh_pearl_in_place(&self, cx: &mut App) {
        use crate::spheres::shared_integration::redacted_error;
        use crate::state::SessionPosture;

        let parent = self.parent.read(cx);
        let posture = SessionPosture::from_session(parent.session.read(cx));
        let state = &self.ui.read(cx).s;
        if !state.picker_open || state.pearl_refresh.busy || !state.picker_pearl.has_api_key {
            return;
        }
        let Some(net) = state
            .picker_pearl
            .profile
            .as_ref()
            .and_then(|p| parent.pearl_client_for(p, cx))
        else {
            return;
        };
        let service = self.service.clone();
        let generation = self.ui.update(cx, |u, cx| {
            u.s.picker_pearl_notice = None;
            cx.notify();
            u.s.pearl_refresh.begin()
        });
        let join = self.service.runtime_bridge().spawn(async move {
            let count = net.fetch_catalog().await?;
            Ok::<_, anyhow::Error>((count, service.pearl_picker_catalog()))
        });
        let abort = join.abort_handle();
        self.ui
            .read(cx)
            .s
            .pearl_refresh
            .abort
            .arm(move || abort.abort());
        let ui = self.ui.downgrade();
        let parent = self.parent.downgrade();
        cx.spawn(async move |cx| {
            let result = join.await;
            let current = parent
                .read_with(cx, |par, cx| {
                    SessionPosture::from_session(par.session.read(cx)) == posture
                        && !par.is_any_break_ui_active(cx)
                })
                .unwrap_or(false);
            let _ = ui.update(cx, |u, cx| {
                if !u.s.pearl_refresh.finish_if(generation) {
                    return;
                }
                if current && u.s.picker_open {
                    u.s.picker_pearl_notice = Some(match result {
                        Ok(Ok((n, fresh))) => {
                            u.s.picker_pearl = fresh;
                            format!("Refreshed {}.", Format::plural(n, "model", "models"))
                        }
                        Ok(Err(e)) => redacted_error(e),
                        Err(_) => "Refresh interrupted. Try again.".into(),
                    });
                }
                cx.notify();
            });
            let _ = parent.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub fn close_picker(&self, w: &mut Window, cx: &mut App) {
        let wid = self.parent.read(cx).window_id.clone();
        clear_saved_picker_state(&wid, cx);
        let previous = self.ui.update(cx, |u, cx| {
            u.s.picker_open = false;
            u.s.reset_picker_catalog();
            cx.notify();
            u.s.picker_return_focus.take()
        });
        let target = previous
            .filter(|focus| focus.is_rendered(w))
            .unwrap_or_else(|| self.parent.read(cx).window_focus.clone());
        w.focus(&target, cx);
    }
    pub fn pick_route(
        &self,
        r: &str,
        mid: &str,
        name: &str,
        cloud: bool,
        w: &mut Window,
        cx: &mut App,
    ) {
        let _ = self
            .service
            .workspace_request_route_change_with_id(r, Some(mid), name, cloud);
        self.close_picker(w, cx);
        self.notify(cx);
    }
}
