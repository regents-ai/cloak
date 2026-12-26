//! A real GPUI workspace with Cloak's disposable offline service and simulated custody.
use crate::{CloakSphere, WorkspaceWindow};
use cloak_desktop_service::DesktopService;
use cloak_platform::chrome::{
    CloakDestination as D, PrivateFundsSubRoute as Money, QuillSubRoute as Q,
};
use gpui_kit::{AppContext as _, TestAppContext, VisualTestContext, base::Root, px, size};

#[gpui_kit::test]
fn quill_workspace_journey(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let db = tempfile::tempdir().unwrap();
    let service = DesktopService::open_fixture_pilot(db.path()).unwrap();
    let mut holder = None;
    let win = cx.add_window(|window, cx| {
        let view = cx.new(|cx| WorkspaceWindow::new(service.clone(), "quill-journey", window, cx));
        holder = Some(view.clone());
        Root::new(view, window, cx)
    });
    let view = holder.unwrap();
    let mut ui = VisualTestContext::from_window(win.into(), cx);
    let navigate = |ui: &mut VisualTestContext, url: &str| {
        let d = D::parse_cloak_url(url).unwrap();
        ui.update(|w, cx| view.update(cx, |ws, cx| assert!(ws.navigate_destination(d, w, cx))));
        ui.run_until_parked();
        ui.update(|_, cx| view.update(cx, |ws, cx| ws.current_destination(cx)))
    };
    let q = |sub| D::Quill { sub };
    for width in [1280., 740.] {
        ui.simulate_window_resize(win.into(), size(px(width), px(760.)));
        ui.run_until_parked();
        assert!(matches!(navigate(&mut ui, "cloak://quill"), D::Chat { .. }));
        for (url, sub) in [
            ("cloak://quill/today", Q::Today),
            ("cloak://quill/agents", Q::Agents),
            ("cloak://quill/memory", Q::Memory),
            ("cloak://quill/predict", Q::Predict),
            ("cloak://quill/research", Q::Research),
        ] {
            assert_eq!(navigate(&mut ui, url), q(sub));
            println!("{width} | {url} | visited");
        }
        for url in [
            "cloak://work/yukon",
            "cloak://regents/techtree",
            "cloak://regents/patchbay",
        ] {
            let dest = navigate(&mut ui, url);
            assert_eq!(dest, D::parse_cloak_url(url).unwrap());
            ui.update(|w, cx| {
                view.update(cx, |ws, cx| {
                    assert!(ws.navigate_back(w, cx));
                    assert_eq!(ws.current_destination(cx), q(Q::Research));
                    assert!(ws.navigate_forward(w, cx));
                    assert_eq!(ws.current_destination(cx), dest);
                    assert!(ws.navigate_back(w, cx));
                })
            });
            ui.run_until_parked();
            println!("{width} | {url} | back + forward");
        }
        assert_eq!(navigate(&mut ui, "cloak://apps/agent-home"), q(Q::Agents));
        assert_eq!(navigate(&mut ui, "cloak://local/quill"), q(Q::Memory));
        assert_eq!(navigate(&mut ui, "cloak://local/predict"), q(Q::Predict));
        assert_eq!(navigate(&mut ui, "cloak://local/skycloak"), q(Q::Controls));
        ui.update(|w, cx| {
            view.update(cx, |ws, cx| {
                ws.select_sphere(CloakSphere::Chat, w, cx);
                assert!(matches!(ws.current_destination(cx), D::Chat { .. }));
            })
        });
        ui.run_until_parked();
        println!("{width} | old links + direct chat | passed");
        for url in [
            "cloak://work/coinbase",
            "cloak://money/coinbase",
            "cloak://private/coinbase",
        ] {
            assert_eq!(
                navigate(&mut ui, url),
                D::PrivateFunds {
                    sub: Money::Coinbase
                }
            );
        }
        assert_eq!(
            navigate(&mut ui, "cloak://money/payments"),
            D::PrivateFunds {
                sub: Money::Payments
            }
        );
        assert_eq!(
            navigate(&mut ui, "cloak://money/private-money"),
            D::PrivateFunds {
                sub: Money::PrivateMoney
            }
        );
        assert_eq!(
            navigate(&mut ui, "cloak://money/accounts"),
            D::PrivateFunds {
                sub: Money::Overview
            }
        );
        assert!(matches!(navigate(&mut ui, "cloak://chat"), D::Chat { .. }));
        println!("{width} | shared Coinbase + Money navigation | passed");
    }
}
