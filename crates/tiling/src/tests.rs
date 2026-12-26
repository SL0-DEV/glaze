//! Invariants and named regressions for changes that used to disturb the focused column.
use super::*;

fn area() -> Rect {
    Rect {
        x: 0.0,
        y: 0.0,
        w: 1200.0,
        h: 800.0,
    }
}
/// A row of windows with room between them.
fn row() -> Settings {
    Settings { style: Style::Scroll, gaps: 16.0, ..Settings::default() }
}
fn layout() -> Layout {
    let mut l = Layout::new(row());
    l.add_monitor("a".into(), area(), area(), 1.0);
    l
}
fn open(l: &mut Layout, id: u64) {
    l.insert(WindowId(id), Constraints::default(), None, None, true);
}
fn check(l: &Layout) {
    let mut ids = std::collections::HashSet::new();
    let mut workspaces = std::collections::HashSet::new();
    for m in &l.monitors {
        assert!(m.workspaces.iter().any(|w| w.id == m.active));
        assert!(m.workspaces.last().unwrap().empty());
    }
    for w in l
        .monitors
        .iter()
        .flat_map(|m| &m.workspaces)
        .chain(&l.detached)
    {
        assert!(workspaces.insert(w.id));
        assert!(w.view.is_finite());
        assert_eq!(w.empty(), w.focused.is_none());
        for c in &w.columns {
            assert!(!c.tiles.is_empty());
            assert!(c.active < c.tiles.len());
            for t in &c.tiles {
                assert!(ids.insert(t.id));
            }
        }
        for f in &w.floating {
            assert!(ids.insert(f.id));
        }
        assert!(
            w.focused
                .is_none_or(|id| w.column(id).is_some() || w.floating.iter().any(|f| f.id == id))
        );
        if let Some(ci) = w.focused.and_then(|id| w.column(id)) {
            assert_eq!(
                Some(w.columns[ci].tiles[w.columns[ci].active].id),
                w.focused
            );
        }
    }
    for t in l.targets() {
        assert!(ids.contains(&t.window) && workspaces.contains(&t.workspace));
        assert!(t.rect.x.is_finite() && t.rect.y.is_finite() && t.rect.w > 0.0 && t.rect.h > 0.0);
    }
}
#[test]
fn defaults_and_bindings_are_valid() {
    Settings::default().validate().unwrap();
}
#[test]
fn floating_windows_follow_the_work_area_and_dpi_through_zero_outputs() {
    let mut l = layout();
    let b = Rect {
        x: 1200.0,
        ..area()
    };
    l.add_monitor("b".into(), b, b, 2.0);
    l.focused_monitor = Some("b".into());
    let original = Rect {
        x: 1500.0,
        y: 200.0,
        w: 600.0,
        h: 400.0,
    };
    l.insert(
        WindowId(1),
        Constraints::default(),
        None,
        Some(original),
        true,
    );
    l.remove_monitor("b");
    assert_eq!(
        l.targets()[0].rect,
        Rect {
            x: 300.0,
            y: 200.0,
            w: 300.0,
            h: 200.0
        }
    );
    l.remove_monitor("a");
    assert!(l.targets().is_empty());
    l.add_monitor("b".into(), b, b, 2.0);
    assert_eq!(l.targets()[0].rect, original);
    let small = Rect {
        x: -800.0,
        w: 800.0,
        h: 600.0,
        ..area()
    };
    l.add_monitor("b".into(), small, small, 1.0);
    let r = l.targets()[0].rect;
    assert!(small.contains(r.x + r.w / 2.0, r.y + r.h / 2.0));
    assert_eq!((r.w, r.h), (300.0, 200.0));
    check(&l);
}
#[test]
fn floating_toggle_remembers_geometry_and_constraints() {
    let mut l = layout();
    let original = Rect {
        x: 200.0,
        y: 150.0,
        w: 400.0,
        h: 300.0,
    };
    let constraints = Constraints {
        min_w: 300.0,
        min_h: 200.0,
        ..Constraints::default()
    };
    l.insert(WindowId(1), constraints, None, Some(original), true);
    l.command(Command::Floating);
    assert!(!l.is_floating(WindowId(1)));
    l.command(Command::Floating);
    assert_eq!(l.targets()[0].rect, original);
    let (mi, wi) = l.locate(WindowId(1)).unwrap();
    assert_eq!(
        l.monitors[mi].workspaces[wi].floating[0].constraints,
        constraints
    );
    l.command(Command::Floating);
    l.remove(WindowId(1));
    assert!(!l.floating_memory.contains_key(&WindowId(1)));
    check(&l);
}
#[test]
fn a_window_that_is_let_out_comes_to_the_middle() {
    let mut l = layout();
    open(&mut l, 1);
    l.command(Command::Floating);
    let (is, area) = (rect(&l, 1), area());
    assert_eq!((is.x + is.w / 2.0, is.y + is.h / 2.0), (area.w / 2.0, area.h / 2.0));
    assert!(is.w <= area.w * 0.7 && is.h <= area.h * 0.8);
    check(&l);
}
#[test]
fn game_bar_screenshot_and_recording_timer_remain_reserved() {
    for key in [0x2C, 0x54] {
        let keybindings = vec![Binding { key, ctrl: false, shift: false, alt: true, command: Command::Overview }];
        let settings = Settings { keybindings, ..Settings::default() };
        assert!(settings.validate().is_err());
    }
}
#[test]
fn full_width_retains_gaps_and_restores_the_previous_width() {
    let mut l = layout();
    open(&mut l, 1);
    let before = l.targets()[0].rect;
    l.command(Command::FullWidth);
    assert_eq!(
        l.targets()[0].rect,
        Rect {
            x: 16.0,
            y: 16.0,
            w: 1168.0,
            h: 768.0
        }
    );
    l.command(Command::FullWidth);
    assert_eq!(l.targets()[0].rect, before);
    l.command(Command::Maximize);
    assert_eq!(l.targets()[0].rect, area());
    l.command(Command::Maximize);
    assert_eq!(l.targets()[0].rect.w, before.w);
}
#[test]
fn on_overflow_keeps_two_half_width_columns_together() {
    let mut l = layout();
    l.settings.center_focused_column = Center::OnOverflow;
    for id in 1..=3 {
        open(&mut l, id);
    }
    assert_eq!(
        l.targets()
            .iter()
            .find(|t| t.window == WindowId(3))
            .unwrap()
            .rect
            .x,
        608.0
    );
}
#[test]
fn on_overflow_centers_when_the_adjacent_pair_cannot_fit() {
    let mut l = layout();
    l.settings.center_focused_column = Center::OnOverflow;
    l.settings.default_width = 2.0 / 3.0;
    open(&mut l, 1);
    open(&mut l, 2);
    let r = l
        .targets()
        .into_iter()
        .find(|t| t.window == WindowId(2))
        .unwrap()
        .rect;
    assert!((r.x - (area().w - r.w) / 2.0).abs() < 0.001);
}
#[test]
fn closing_just_opened_column_restores_view() {
    let mut l = layout();
    open(&mut l, 1);
    let before = l.targets();
    open(&mut l, 2);
    l.remove(WindowId(2));
    assert_eq!(l.focused(), Some(WindowId(1)));
    assert_eq!(l.targets(), before);
}
#[test]
fn closing_a_consumed_temporary_window_restores_the_correct_tab() {
    let mut l = layout();
    open(&mut l, 1);
    open(&mut l, 2);
    l.command(Command::Consume);
    l.focus(WindowId(1));
    open(&mut l, 3);
    l.command(Command::Consume);
    l.command(Command::Tabbed);
    l.remove(WindowId(3));
    assert_eq!(l.focused(), Some(WindowId(1)));
    assert!(
        l.targets()
            .iter()
            .any(|t| t.window == WindowId(1) && t.visible)
    );
    check(&l);
}
#[test]
fn closing_a_preceding_tab_keeps_focus_with_and_without_outputs() {
    for detached in [false, true] {
        let mut l = layout();
        open(&mut l, 1);
        open(&mut l, 2);
        l.command(Command::Consume);
        open(&mut l, 3);
        l.command(Command::Consume);
        l.focus(WindowId(2));
        l.command(Command::Tabbed);
        if detached {
            l.remove_monitor("a");
        }
        l.remove(WindowId(1));
        check(&l);
        let w = if detached {
            &l.detached[0]
        } else {
            &l.monitors[0].workspaces[0]
        };
        assert_eq!(w.focused, Some(WindowId(2)));
        assert_eq!(w.columns[0].tiles[w.columns[0].active].id, WindowId(2));
    }
}
#[test]
fn closing_left_column_preserves_focused_screen_position() {
    let mut l = layout();
    for id in 1..5 {
        open(&mut l, id);
    }
    let before = l
        .targets()
        .into_iter()
        .find(|t| t.window == WindowId(4))
        .unwrap()
        .rect;
    l.remove(WindowId(1));
    assert_eq!(
        l.targets()
            .into_iter()
            .find(|t| t.window == WindowId(4))
            .unwrap()
            .rect,
        before
    );
}
#[test]
fn closing_a_left_column_keeps_the_temporary_views_anchor() {
    let mut l = layout();
    for id in 1..=3 {
        open(&mut l, id);
    }
    let before = l
        .targets()
        .into_iter()
        .find(|t| t.window == WindowId(3))
        .unwrap()
        .rect;
    open(&mut l, 4);
    l.remove(WindowId(1));
    l.remove(WindowId(4));
    assert_eq!(l.focused(), Some(WindowId(3)));
    assert_eq!(
        l.targets()
            .into_iter()
            .find(|t| t.window == WindowId(3))
            .unwrap()
            .rect,
        before
    );
}
#[test]
fn closing_a_float_returns_focus_to_the_tiled_layer() {
    let mut l = layout();
    open(&mut l, 1);
    l.insert(
        WindowId(2),
        Constraints::default(),
        None,
        Some(area()),
        true,
    );
    l.focus(WindowId(1));
    l.focus(WindowId(2));
    l.remove(WindowId(2));
    assert_eq!(l.focused(), Some(WindowId(1)));
}
#[test]
fn layer_switch_returns_to_the_last_keyboard_focused_tile() {
    let mut l = layout();
    open(&mut l, 1);
    open(&mut l, 2);
    l.command(Command::Focus(Direction::Left));
    l.insert(
        WindowId(3),
        Constraints::default(),
        None,
        Some(area()),
        false,
    );
    l.command(Command::FocusLayer);
    assert_eq!(l.focused(), Some(WindowId(3)));
    l.command(Command::FocusLayer);
    assert_eq!(l.focused(), Some(WindowId(1)));
    check(&l);
}
#[test]
fn closing_a_temporary_window_after_its_anchor_closed_still_refocuses() {
    let mut l = layout();
    for id in 1..=3 {
        open(&mut l, id);
    }
    l.remove(WindowId(2));
    l.remove(WindowId(3));
    assert_eq!(l.focused(), Some(WindowId(1)));
}
#[test]
fn explicit_focus_forgets_temporary_view() {
    let mut l = layout();
    for id in 1..4 {
        open(&mut l, id);
    }
    l.focus(WindowId(1));
    l.focus(WindowId(3));
    l.remove(WindowId(3));
    assert_eq!(l.focused(), Some(WindowId(2)));
}
#[test]
fn minimum_wins_over_maximum() {
    let mut l = layout();
    l.insert(
        WindowId(1),
        Constraints {
            min_w: 900.0,
            max_w: Some(200.0),
            ..Constraints::default()
        },
        None,
        None,
        true,
    );
    assert_eq!(l.targets()[0].rect.w, 900.0);
    l.command(Command::FullWidth);
    assert_eq!(l.targets()[0].rect.w, 900.0);
}
#[test]
fn a_left_clients_size_request_does_not_move_the_focused_window() {
    let mut l = layout();
    for id in 1..=3 {
        open(&mut l, id);
    }
    let before = l
        .targets()
        .into_iter()
        .find(|t| t.window == WindowId(3))
        .unwrap()
        .rect;
    l.learn_minimum(WindowId(1), 900.0, 0.0);
    assert_eq!(
        l.targets()
            .into_iter()
            .find(|t| t.window == WindowId(3))
            .unwrap()
            .rect,
        before
    );
    l.resize_column(WindowId(2), 300.0);
    assert_eq!(
        l.targets()
            .into_iter()
            .find(|t| t.window == WindowId(3))
            .unwrap()
            .rect,
        before
    );
}
#[test]
fn a_stack_members_minimum_keeps_the_focused_column_visible() {
    let mut l = layout();
    open(&mut l, 1);
    open(&mut l, 2);
    l.command(Command::Consume);
    l.learn_minimum(WindowId(1), 1200.0, 0.0);
    assert!(
        l.targets()
            .iter()
            .any(|t| t.window == WindowId(2) && t.visible)
    );
}
#[test]
fn portrait_rotates_both_layout_axes() {
    let mut l = Layout::new(row());
    let r = Rect {
        w: 800.0,
        h: 1200.0,
        ..area()
    };
    l.add_monitor("portrait".into(), r, r, 1.0);
    open(&mut l, 1);
    let r = l.targets()[0].rect;
    assert_eq!(r.w, 768.0);
    assert_eq!(r.h, 576.0);
}
#[test]
fn reconnect_returns_workspaces_unless_opened_on_survivor() {
    let mut l = layout();
    l.add_monitor("b".into(), area(), area(), 1.5);
    open(&mut l, 1);
    l.remove_monitor("a");
    assert_eq!(l.locate(WindowId(1)).unwrap().0, 0);
    l.add_monitor("a".into(), area(), area(), 1.0);
    assert_eq!(l.monitors[l.locate(WindowId(1)).unwrap().0].id, "a");
    l.remove_monitor("a");
    l.focus(WindowId(1));
    open(&mut l, 2);
    l.add_monitor("a".into(), area(), area(), 1.0);
    assert_eq!(l.monitors[l.locate(WindowId(1)).unwrap().0].id, "b");
}
#[test]
fn zero_monitors_preserves_windows() {
    let mut l = layout();
    open(&mut l, 1);
    l.remove_monitor("a");
    assert!(l.targets().is_empty());
    assert_eq!(l.detached[0].columns[0].tiles[0].id, WindowId(1));
    l.add_monitor("a".into(), area(), area(), 1.0);
    assert!(l.locate(WindowId(1)).is_some());
}
#[test]
fn closing_a_float_without_any_outputs_keeps_the_remaining_float_focused() {
    let mut l = layout();
    for id in 1..=2 {
        l.insert(
            WindowId(id),
            Constraints::default(),
            None,
            Some(area()),
            true,
        );
    }
    l.remove_monitor("a");
    l.remove(WindowId(2));
    assert_eq!(l.detached[0].focused, Some(WindowId(1)));
    check(&l);
}
#[test]
fn closing_the_last_detached_float_returns_to_the_selected_tab() {
    let mut l = layout();
    open(&mut l, 1);
    open(&mut l, 2);
    l.command(Command::Consume);
    l.insert(
        WindowId(3),
        Constraints::default(),
        None,
        Some(area()),
        true,
    );
    l.remove_monitor("a");
    l.remove(WindowId(3));
    assert_eq!(l.detached[0].focused, Some(WindowId(2)));
    check(&l);
}
#[test]
fn a_smaller_output_refits_the_focused_column() {
    let mut l = layout();
    for id in 1..=4 {
        open(&mut l, id);
    }
    let smaller = Rect {
        w: 800.0,
        h: 600.0,
        ..area()
    };
    l.add_monitor("a".into(), smaller, smaller, 1.5);
    assert!(
        l.targets()
            .iter()
            .find(|t| t.window == WindowId(4))
            .unwrap()
            .visible
    );
    assert_eq!(l.focused(), Some(WindowId(4)));
}
#[test]
fn unplug_and_reconnect_keep_the_active_workspace_and_focus() {
    let mut l = layout();
    let smaller = Rect {
        w: 800.0,
        h: 600.0,
        ..area()
    };
    l.add_monitor("b".into(), smaller, smaller, 1.5);
    for id in 1..=4 {
        open(&mut l, id);
    }
    l.remove_monitor("a");
    assert_eq!(l.focused(), Some(WindowId(4)));
    assert!(
        l.targets()
            .iter()
            .find(|t| t.window == WindowId(4))
            .unwrap()
            .visible
    );
    l.add_monitor("a".into(), area(), area(), 1.0);
    assert_eq!(l.focused(), Some(WindowId(4)));
    assert_eq!(l.focused_monitor.as_deref(), Some("a"));
    check(&l);
}
#[test]
fn owner_loops_do_not_recurse() {
    let mut l = layout();
    l.insert(
        WindowId(1),
        Constraints::default(),
        Some(WindowId(1)),
        None,
        true,
    );
    l.insert(
        WindowId(2),
        Constraints::default(),
        Some(WindowId(1)),
        Some(area()),
        true,
    );
    check(&l);
}
#[test]
fn tabbed_columns_park_inactive_tabs() {
    let mut l = layout();
    open(&mut l, 1);
    open(&mut l, 2);
    l.command(Command::Consume);
    l.command(Command::Tabbed);
    let t = l.targets();
    assert_eq!(t.iter().filter(|t| t.visible).count(), 1);
    assert!(t.iter().find(|t| t.window == WindowId(2)).unwrap().visible);
}
#[test]
fn a_window_that_comes_back_gets_its_column_and_width() {
    let mut l = layout();
    for id in 1..=3 {
        open(&mut l, id);
    }
    l.focus(WindowId(2));
    l.command(Command::CycleWidth);
    let saved = l.suspend(WindowId(2)).unwrap();
    l.resume(saved, true);
    let w = &l.monitors[0].workspaces[0];
    assert_eq!(w.columns[1].tiles[0].id, WindowId(2));
    assert_eq!(w.columns[1].width, 2.0 / 3.0);
}
#[test]
fn the_row_leaves_no_room_empty_while_a_window_waits_outside() {
    let mut l = layout();
    for id in 1..=3 {
        open(&mut l, id);
    }
    assert!(rect(&l, 1).x < 0.0, "three halves don't fit");
    l.remove(WindowId(2));
    assert_eq!(rect(&l, 1).x, 16.0);
    assert_eq!(rect(&l, 3).x + rect(&l, 3).w, area().w - 16.0);
}
#[test]
fn one_that_comes_back_behind_moves_no_other() {
    let mut l = layout();
    for id in [1, 3, 2] {
        open(&mut l, id);
    }
    let before = l
        .targets()
        .into_iter()
        .find(|t| t.window == WindowId(2))
        .unwrap()
        .rect;
    let saved = l.suspend(WindowId(1)).unwrap();
    l.resume(saved, false);
    assert_eq!(
        l.targets()
            .into_iter()
            .find(|t| t.window == WindowId(2))
            .unwrap()
            .rect,
        before
    );
}
#[test]
fn a_window_that_comes_back_gets_its_stack_and_tab() {
    let mut l = layout();
    open(&mut l, 1);
    open(&mut l, 2);
    l.command(Command::Consume);
    l.command(Command::Tabbed);
    let saved = l.suspend(WindowId(2)).unwrap();
    l.resume(saved, true);
    let w = &l.monitors[0].workspaces[0];
    assert_eq!(w.columns.len(), 1);
    assert_eq!(w.columns[0].tiles.len(), 2);
    assert!(w.columns[0].tabbed);
    assert_eq!(w.columns[0].tiles[w.columns[0].active].id, WindowId(2));
    check(&l);
}
#[test]
fn keyboard_output_and_workspace_moves_carry_the_entire_column() {
    let mut l = layout();
    let second = Rect {
        x: 2000.0,
        ..area()
    };
    l.add_monitor("b".into(), second, second, 1.0);
    open(&mut l, 1);
    open(&mut l, 2);
    l.command(Command::Consume);
    l.command(Command::Tabbed);
    l.command(Command::CycleWidth);
    l.command(Command::MoveMonitor(Direction::Right));
    let (mi, wi) = l.locate(WindowId(2)).unwrap();
    assert_eq!(l.monitors[mi].id, "b");
    assert_eq!(l.locate(WindowId(1)), Some((mi, wi)));
    assert_eq!(l.monitors[mi].workspaces[wi].columns[0].width, 2.0 / 3.0);
    assert!(l.monitors[mi].workspaces[wi].columns[0].tabbed);
    let workspace = l.monitors[mi].workspaces[wi].id;
    l.command(Command::MoveWorkspace(Direction::Down));
    let (mi, wi) = l.locate(WindowId(2)).unwrap();
    assert_eq!(l.locate(WindowId(1)), Some((mi, wi)));
    assert_ne!(l.monitors[mi].workspaces[wi].id, workspace);
    check(&l);
}
#[test]
fn a_maximized_window_keeps_its_place_in_the_stack() {
    let mut l = layout();
    open(&mut l, 1);
    open(&mut l, 2);
    l.command(Command::Consume);
    let before = l.targets();
    l.command(Command::Maximize);
    let targets = l.targets();
    assert_eq!(targets.iter().filter(|t| t.visible).count(), 1);
    assert_eq!(rect(&l, 2), area());
    l.command(Command::Maximize);
    assert_eq!(l.targets(), before);
}
#[test]
fn maximized_tabbed_columns_show_one_window_to_the_work_area_edges() {
    let mut l = layout();
    open(&mut l, 1);
    open(&mut l, 2);
    l.command(Command::Consume);
    l.command(Command::Tabbed);
    l.command(Command::Maximize);
    let targets = l.targets();
    let active = targets.iter().find(|t| t.window == WindowId(2)).unwrap();
    assert!(active.visible);
    assert_eq!(active.rect, area());
    assert!(
        !targets
            .iter()
            .find(|t| t.window == WindowId(1))
            .unwrap()
            .visible
    );
    l.command(Command::Maximize);
    let (mi, wi) = l.locate(WindowId(2)).unwrap();
    assert_eq!(l.monitors[mi].workspaces[wi].columns.len(), 1);
    check(&l);
}
#[test]
fn drop_at_column_center_joins_and_edge_inserts() {
    let mut l = layout();
    open(&mut l, 1);
    open(&mut l, 2);
    l.focus(WindowId(1));
    let r = l
        .targets()
        .into_iter()
        .find(|t| t.window == WindowId(1))
        .unwrap()
        .rect;
    l.drop_at(WindowId(2), r.x + r.w / 2.0, r.y + r.h / 2.0);
    assert_eq!(l.monitors[0].workspaces[0].columns.len(), 1);
    assert_eq!(l.monitors[0].workspaces[0].columns[0].tiles.len(), 2);
    check(&l);
}
#[test]
fn stacked_minima_are_allocated_before_weighted_heights() {
    let mut l = layout();
    l.insert(
        WindowId(1),
        Constraints {
            min_h: 600.0,
            ..Constraints::default()
        },
        None,
        None,
        true,
    );
    open(&mut l, 2);
    l.command(Command::Consume);
    let t = l.targets();
    assert_eq!(
        t.iter().find(|t| t.window == WindowId(1)).unwrap().rect.h,
        600.0
    );
    assert_eq!(
        t.iter().find(|t| t.window == WindowId(2)).unwrap().rect.h,
        152.0
    );
}

fn rect(l: &Layout, id: u64) -> Rect {
    l.targets().into_iter().find(|t| t.window == WindowId(id)).unwrap().rect
}
fn visible(l: &Layout, id: u64) -> bool {
    l.targets().iter().any(|t| t.window == WindowId(id) && t.visible)
}
/// The windows on the screen, column by column.
fn columns(l: &Layout) -> Vec<Vec<u64>> {
    let m = &l.monitors[0];
    let w = m.workspaces.iter().find(|w| w.id == m.active).unwrap();
    w.columns.iter().map(|c| c.tiles.iter().map(|t| t.id.0).collect()).collect()
}
fn sharing() -> Layout {
    let mut l = Layout::new(Settings { style: Style::Share, ..row() });
    l.add_monitor("a".into(), area(), area(), 1.0);
    l
}
#[test]
fn windows_share_the_screen_and_take_the_room_of_one_that_closes() {
    let mut l = sharing();
    open(&mut l, 1);
    assert_eq!(rect(&l, 1), Rect { x: 16.0, y: 16.0, w: 1168.0, h: 768.0 });
    open(&mut l, 2);
    assert_eq!((rect(&l, 1).w, rect(&l, 2).x), (576.0, 608.0));
    for id in 3..=5 {
        open(&mut l, id);
    }
    assert_eq!(columns(&l), [vec![1, 4], vec![2, 3, 5]]);
    l.remove(WindowId(4));
    assert_eq!(columns(&l), [vec![1, 5], vec![2, 3]], "neither side has two more than the other");
    for id in [5, 3, 1] {
        l.remove(WindowId(id));
    }
    assert_eq!(rect(&l, 2), Rect { x: 16.0, y: 16.0, w: 1168.0, h: 768.0 });
    // A wide screen has three beside one another.
    let mut wide = sharing();
    let all = Rect { w: 3440.0, h: 1440.0, ..area() };
    wide.add_monitor("a".into(), all, all, 1.0);
    for id in 1..=4 {
        open(&mut wide, id);
    }
    assert_eq!(columns(&wide), [vec![1], vec![2], vec![3, 4]]);
    // Beside a smaller one two are left.
    wide.add_monitor("a".into(), area(), area(), 1.0);
    assert_eq!(columns(&wide), [vec![1, 4], vec![2, 3]]);
}
#[test]
fn a_pulled_side_takes_from_the_window_beside_it_alone() {
    let mut l = sharing();
    let all = Rect { w: 3440.0, h: 1440.0, ..area() };
    l.add_monitor("a".into(), all, all, 1.0);
    for id in 1..=4 {
        open(&mut l, id);
    }
    let (first, second, third) = (rect(&l, 1), rect(&l, 2), rect(&l, 3));
    l.resize(WindowId(2), Rect { w: second.w + 200.0, ..second });
    assert_eq!(rect(&l, 1), first);
    assert!((rect(&l, 2).w - second.w - 200.0).abs() < 0.01 && (rect(&l, 3).w - third.w + 200.0).abs() < 0.01);
    l.resize(WindowId(2), Rect { x: second.x - 100.0, w: second.w + 300.0, ..second });
    assert!((rect(&l, 1).w - first.w + 100.0).abs() < 0.01 && (rect(&l, 3).w - third.w + 200.0).abs() < 0.01);
    // The lower one of a column, and a side with nothing beside it.
    l.resize(WindowId(4), Rect { y: rect(&l, 4).y - 50.0, h: rect(&l, 4).h + 50.0, ..rect(&l, 4) });
    assert!((rect(&l, 4).h - rect(&l, 3).h - 100.0).abs() < 0.01);
    let before = l.targets();
    l.resize(WindowId(1), Rect { x: 200.0, w: rect(&l, 1).w - 184.0, ..rect(&l, 1) });
    assert_eq!(l.targets(), before);
    check(&l);
}
#[test]
fn arrows_with_shift_change_places_and_make_rows() {
    let mut l = sharing();
    for id in 1..=3 {
        open(&mut l, id);
    }
    assert_eq!(columns(&l), [vec![1], vec![2, 3]]);
    l.command(Command::Move(Direction::Left));
    assert_eq!((columns(&l), l.focused()), (vec![vec![3], vec![2, 1]], Some(WindowId(3))));
    l.command(Command::Move(Direction::Right));
    assert_eq!(columns(&l), [vec![2], vec![3, 1]]);
    l.command(Command::Move(Direction::Down));
    assert_eq!(columns(&l), [vec![2], vec![1, 3]]);
    l.remove(WindowId(1));
    l.command(Command::Move(Direction::Down));
    assert_eq!(columns(&l), [vec![2, 3]], "one above the other");
    l.command(Command::Move(Direction::Right));
    assert_eq!(columns(&l), [vec![2], vec![3]]);
    check(&l);
}
#[test]
fn the_last_place_leads_to_the_next_display() {
    let mut l = sharing();
    let b = Rect { x: 1200.0, ..area() };
    l.add_monitor("b".into(), b, b, 1.0);
    open(&mut l, 1);
    open(&mut l, 2);
    l.command(Command::Move(Direction::Right));
    assert_eq!((rect(&l, 1).w, rect(&l, 2)), (1168.0, Rect { x: 1216.0, y: 16.0, w: 1168.0, h: 768.0 }));
    l.command(Command::Focus(Direction::Left));
    assert_eq!(l.focused(), Some(WindowId(1)));
    l.command(Command::Focus(Direction::Left));
    assert_eq!(l.focused(), Some(WindowId(1)), "nothing further");
    l.drop_at(WindowId(1), 1500.0, 400.0);
    assert_eq!((rect(&l, 2).x, rect(&l, 1).x), (1216.0, 1808.0), "both share the other display");
    l.command(Command::MoveMonitor(Direction::Left));
    assert_eq!(l.landing(WindowId(1), 1500.0, 400.0), Some(Rect { x: 1808.0, y: 16.0, w: 576.0, h: 768.0 }));
    l.command(Command::MoveMonitor(Direction::Right));
    assert_eq!(l.landing(WindowId(1), 100.0, 100.0), Some(Rect { x: 16.0, y: 16.0, w: 1168.0, h: 768.0 }));
}
#[test]
fn a_zoomed_window_covers_the_others_until_one_is_chosen() {
    let mut l = sharing();
    for id in 1..=3 {
        open(&mut l, id);
    }
    let before = l.targets();
    l.command(Command::FullWidth);
    assert!(visible(&l, 3) && !visible(&l, 1) && !visible(&l, 2));
    assert_eq!(rect(&l, 3), Rect { x: 16.0, y: 16.0, w: 1168.0, h: 768.0 });
    l.command(Command::FullWidth);
    assert_eq!(l.targets(), before);
    l.command(Command::FullWidth);
    l.focus(WindowId(1));
    assert_eq!(l.targets(), before);
}
#[test]
fn windows_too_large_for_their_part_overlap_and_stay_on_the_screen() {
    let mut l = sharing();
    for id in 1..=2 {
        l.insert(WindowId(id), Constraints { min_w: 800.0, ..Constraints::default() }, None, None, true);
    }
    assert!(visible(&l, 1) && visible(&l, 2));
    assert_eq!((rect(&l, 2).x, rect(&l, 2).w), (384.0, 800.0));
    l.learn_minimum(WindowId(2), 700.0, 790.0);
    assert_eq!((rect(&l, 2).y, rect(&l, 2).h), (0.0, 790.0));
}
#[test]
fn a_maximized_window_returns_to_its_place() {
    let mut l = sharing();
    for id in 1..=3 {
        open(&mut l, id);
    }
    let before = columns(&l);
    for id in 1..=3 {
        let saved = l.suspend(WindowId(id)).unwrap();
        assert_eq!(columns(&l).len(), 2);
        l.resume(saved, true);
        assert_eq!(columns(&l), before, "{id}");
    }
}
#[test]
fn another_style_keeps_the_order() {
    let mut l = sharing();
    for id in 1..=4 {
        open(&mut l, id);
    }
    l.configure(row());
    assert_eq!(columns(&l), [[1], [4], [2], [3]]);
    assert_eq!(rect(&l, 1).w, 576.0);
    l.configure(Settings { style: Style::Share, ..row() });
    assert_eq!(columns(&l).len(), 2);
    check(&l);
}
#[test]
fn keys_are_written_only_if_they_are_others() {
    let mut settings = Settings { style: Style::Share, ..Settings::default() };
    let json = serde_json::to_value(&settings).unwrap();
    assert!(json.get("keybindings").is_none() && json.get("gaps").is_none());
    assert_eq!(serde_json::from_value::<Settings>(json).unwrap(), settings);
    settings.keybindings.truncate(1);
    settings.float = vec!["spotify.exe".into()];
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(serde_json::from_value::<Settings>(json).unwrap(), settings);
    settings.float = vec!["C:\\spotify.exe".into()];
    assert!(settings.validate().is_err());
}
/// Numbers that look random and are the same every time.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }
}
#[test]
fn whatever_happens_every_window_keeps_one_place() {
    use Direction::*;
    let directions = [Left, Right, Up, Down];
    for seed in 1..=400 {
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed));
        let share = seed % 2 == 0;
        let mut l = if share { sharing() } else { layout() };
        for _ in 0..150 {
            let (id, size) = (WindowId(dice.roll(24)), dice.roll(2000) as f64 + 1.0);
            let direction = directions[dice.roll(4) as usize];
            let commands = [
                Command::Focus(direction),
                Command::Move(direction),
                Command::FocusMonitor(direction),
                Command::MoveMonitor(direction),
                Command::Workspace(direction),
                Command::MoveWorkspace(direction),
                Command::CycleWidth,
                Command::CycleHeight,
                Command::FullWidth,
                Command::Maximize,
                Command::Center,
                Command::Floating,
                Command::FocusLayer,
                Command::Tabbed,
                Command::Consume,
                Command::Expel,
            ];
            let step = dice.roll(20);
            match step {
                0..=2 => {
                    let (min_w, min_h) = (size, size % 400.0);
                    let limits = Constraints { min_w, min_h, max_w: Some(size / 2.0), max_h: Some(size / 3.0) };
                    let (old, active) = (l.targets(), dice.roll(2) == 0);
                    l.insert(id, limits, None, None, active);
                    for t in old.iter().filter(|_| !share) {
                        let new = rect(&l, t.window.0);
                        assert_eq!((new.w, new.h), (t.rect.w, t.rect.h), "a new window resizes nobody in a row");
                    }
                }
                3 => {
                    let focused = l.focused();
                    let before = focused.map(|id| rect(&l, id.0).x);
                    l.remove(id);
                    if let Some(kept) = focused.filter(|f| *f != id && !share) {
                        // It stays under the eyes, unless the row closes up room at an end.
                        let (mi, wi) = l.locate(kept).unwrap();
                        let (m, columns) = (&l.monitors[mi], l.monitors[mi].workspaces[wi].columns.len());
                        let end = (l.start(mi, wi, columns) - m.area.w / m.scale).max(0.0);
                        let view = m.workspaces[wi].view;
                        let stays = (before.unwrap() - rect(&l, kept.0).x).abs() < 0.001;
                        assert!(stays || view == 0.0 || (view - end).abs() < 0.001);
                    }
                }
                4 => _ = l.focus(id),
                5 => _ = l.remove_monitor("a"),
                6 => _ = l.add_monitor("a".into(), area(), area(), size / 400.0),
                7 => _ = l.learn_minimum(id, size, size / 4.0),
                8 => _ = l.resize_column(id, size),
                9 => {
                    if let Some(saved) = l.suspend(id) {
                        l.resume(saved, false);
                    }
                }
                10 => _ = l.float_at(id, Rect { x: 50.0, y: 60.0, w: 300.0, h: 200.0 }),
                11 => _ = l.drop_at(id, size % 1200.0, size % 800.0),
                12 => _ = l.drop_on_workspace(id, "a", size as usize % 3, size as usize % 2 == 0),
                13 => _ = l.add_monitor("b".into(), area(), area(), 1.5),
                14 => _ = l.remove_monitor("b"),
                15 => {
                    let floating = (dice.roll(2) == 0).then_some(area());
                    l.insert(id, Constraints::default(), Some(WindowId((id.0 + 1) % 24)), floating, false);
                }
                16 => _ = l.resize(id, Rect { x: 20.0, y: 20.0, w: size, h: size / 2.0 }),
                17 => {
                    let to = l.monitors.first().map(|m| m.workspaces[size as usize % m.workspaces.len()].id);
                    if let Some(to) = to {
                        let at = (size % 1200.0, size % 800.0);
                        l.hint(id, to, at.0, at.1);
                        l.drop_in(id, to, at, Rect { x: at.0, y: at.1, w: 300.0, h: 200.0 });
                    }
                }
                _ => {}
            }
            let command = commands[dice.roll(commands.len() as u64) as usize];
            l.command(command);
            check(&l);
        }
    }
}
#[test]
fn the_next_of_a_row_peeks_in_but_never_onto_another_display() {
    let mut l = layout();
    open(&mut l, 1);
    open(&mut l, 2);
    l.command(Command::CycleWidth);
    let peeks = |l: &Layout| l.targets().iter().find(|t| t.window == WindowId(1)).unwrap().visible;
    assert!(rect(&l, 1).x < 0.0 && peeks(&l));
    let beside = Rect { x: -area().w, ..area() };
    l.add_monitor("b".into(), beside, beside, 1.0);
    assert!(!peeks(&l));
    l.remove_monitor("b");
    l.command(Command::FullWidth);
    assert!(!peeks(&l), "only its shadow would show");
}
#[test]
fn a_window_dropped_on_a_workspace_that_is_not_in_front_goes_where_the_hint_was() {
    let mut l = layout();
    (1..=3).for_each(|id| open(&mut l, id));
    l.command(Command::MoveWorkspace(Direction::Down));
    let (first, second) = (l.monitors[0].workspaces[0].id, l.monitors[0].active);
    assert_ne!(first, second);
    // Window 3 is alone on the second. It goes to the right side of 1, on the first.
    let one = l.targets().into_iter().find(|t| t.window == WindowId(1)).unwrap().rect;
    let (x, y) = (one.x + one.w * 0.95, one.y + one.h / 2.0);
    let hint = l.hint(WindowId(3), first, x, y).unwrap();
    assert!(hint.x > one.x + one.w / 2.0 && (hint.x + hint.w - one.x - one.w).abs() < 0.001);
    l.drop_in(WindowId(3), first, (x, y), one);
    let row: Vec<u64> = l.monitors[0].workspaces[0].columns.iter().map(|c| c.tiles[0].id.0).collect();
    assert_eq!((row, l.monitors[0].active, l.focused()), (vec![1, 3, 2], first, Some(WindowId(3))));
    check(&l);

    // On an empty one it gets all of it.
    let empty = l.monitors[0].workspaces.last().unwrap().id;
    assert_eq!(l.hint(WindowId(3), empty, 600.0, 400.0).unwrap().w, area().w - 32.0, "but the gaps");
    l.drop_in(WindowId(3), empty, (600.0, 400.0), one);
    assert_eq!((l.monitors[0].active, l.focused()), (empty, Some(WindowId(3))));
    check(&l);

    // One that floats is where it was let go, and nothing is marked for it.
    l.command(Command::Floating);
    assert_eq!(l.hint(WindowId(3), first, 600.0, 400.0), None);
    let picture = Rect { x: 200.0, y: 100.0, w: 300.0, h: 200.0 };
    l.drop_in(WindowId(3), first, (350.0, 200.0), picture);
    assert_eq!((rect(&l, 3), l.is_floating(WindowId(3))), (picture, true));
    check(&l);
}

/// Two windows, the first wider than its half: the second gets all the rest, not only its least.
#[test]
fn what_one_window_takes_too_much_the_others_share() {
    assert_eq!(divide(&[(1.0, 746.0, None), (1.0, 406.0, None)], 1256.0), [746.0, 510.0]);
    assert_eq!(divide(&[(1.0, 100.0, None), (2.0, 700.0, None), (1.0, 100.0, None)], 1000.0), [150.0, 700.0, 150.0]);
    assert_eq!(divide(&[(1.0, 600.0, None), (1.0, 600.0, None)], 1000.0), [600.0, 600.0]);
}
